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
    edit::{self, Clip, Edit, Mark, Media, Step, Stems, Track as Lane},
    engine::{self, Engine, Sound, Span},
    look, markers, player::{Player, Track, What},
    project::{self, Loaded, Project, Split},
    root,
};

/// How a song's speed in the mix differs from its own, if it's noticeable.
pub fn describe_speed(speed: f64) -> Option<String> {
    let percent = ((speed - 1.0) * 100.0).round();
    (percent.abs() >= 2.0).then(|| format!("{}% {}", percent.abs(), if percent > 0.0 { "faster" } else { "slower" }))
}

pub enum State {
    Waiting,
    /// Since when, and whether it was split before.
    Preparing(Instant, bool),
    Ready(Arc<Loaded>),
    Failed(String),
}

enum Msg {
    Preparing(u64, bool),
    Loaded(u64, Result<Arc<Loaded>, String>),
    Heard(u64, Stems, Result<Track, String>),
    Arranged(Result<Vec<Placed>, String>),
    Saved(Result<String, String>),
    Copied(Result<PathBuf, String>),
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
    /// Marks parts to cut out.
    Mark,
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

/// A mark being drawn, or having one of its ends moved.
pub struct Marking {
    /// The end that stays put.
    pub anchor: f64,
    pub track: Option<usize>,
    /// The other marks, and all of them as they were.
    pub others: Vec<Mark>,
    pub before: Vec<Mark>,
}

/// Where things are in the song at the top, in seconds.
#[derive(Default)]
pub struct Top {
    pub media: u64,
    pub at: f64,
    /// Where a part to leave out was started, until it's ended.
    pub cut_from: Option<f64>,
    /// A part being dragged over to leave out.
    pub drag: Option<(f64, f64)>,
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
    DropMarker,
    NextMarker,
    PreviousMarker,
    CutFrom,
    CutTo,
    CutOut,
    CutOutSilent,
    ClearMarks,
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

/// Saving the project under another name.
pub struct SaveAs {
    pub name: String,
    pub folder: PathBuf,
    pub copying: bool,
    pub problem: Option<String>,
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
    pub marking: Option<Marking>,
    /// Where a mark was started at the playhead, until it's ended.
    pub mark_from: Option<f64>,
    /// Whether the song at the top was used last, and not the timeline: keys
    /// for playing and marking go to that one.
    pub on_top: bool,
    pub top: Top,
    /// The marker being renamed, and whether that's only just begun.
    pub naming: Option<(u64, bool)>,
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
    pub save_as: Option<SaveAs>,
    /// Another project to open in place of this one.
    pub open_next: Option<PathBuf>,
}

impl Desk {
    pub fn open(file: &Path, ctx: &egui::Context) -> anyhow::Result<Desk> {
        let project = Project::open(file)?;
        let (tx, rx) = mpsc::channel();
        let (load, queue) = mpsc::channel::<(u64, PathBuf, PathBuf)>();
        let (to_desk, repaint) = (tx.clone(), ctx.clone());
        std::thread::Builder::new().name("loader".into()).spawn(move || {
            for (id, file, origin) in queue {
                let split = Split::find(&file).or_else(|| Split::find(&origin)).is_some();
                if to_desk.send(Msg::Preparing(id, split)).is_err() {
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
            marking: None,
            mark_from: None,
            on_top: false,
            top: Top::default(),
            naming: None,
            play_when_ready: false,
            meter: 0.0,
            auto: None,
            arranging: false,
            export: None,
            saving: false,
            message: None,
            message_since: None,
            leave: false,
            save_as: None,
            open_next: None,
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
            // Any file of a song that's already split brings in all of it.
            let split = Split::find(&path);
            if split.is_none() && path.is_dir() {
                self.complain(format!("{} isn't a folder of a song split by rusty-mixer", path.display()));
                continue;
            }
            let path = split.as_ref().map_or(path, Split::original);
            let music = path.extension().and_then(|e| e.to_str()).is_some_and(|e| crate::MUSIC_FILES.contains(&e.to_lowercase().as_str()));
            if !music {
                self.complain(format!("{} isn't a music file this can read", path.display()));
                continue;
            }
            if let Some(m) = self.project.edit.media.iter().find(|m| m.origin == path) {
                self.message = Some((format!("{} is already in the project", m.name), false));
                continue;
            }
            // One from this project's own folder stays where it is.
            let own = split.as_ref().and_then(|s| {
                let inside = s.dir.canonicalize().ok()?.strip_prefix(self.dir().canonicalize().ok()?).ok()?.to_path_buf();
                inside.starts_with("Media").then(|| inside.join(path.file_name().unwrap_or_default()))
            });
            if let Some(m) = self.project.edit.media.iter().find(|m| own.as_ref().is_some_and(|own| own.parent() == m.file.parent())) {
                self.message = Some((format!("{} is already in the project. Its pieces and No vocals are under it in the list", m.name), false));
                continue;
            }
            let taken: Vec<&Path> = self.project.edit.media.iter().map(|m| m.file.as_path()).collect();
            let file = own.unwrap_or_else(|| project::place_for(&self.dir(), &path, &taken));
            let id = self.new_id();
            let color = self.project.edit.media.iter().map(|m| m.color + 1).max().unwrap_or(0);
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            self.get_ready(id, self.dir().join(&file), path.clone());
            self.project.edit.media.push(Media { id, name, file, origin: path, color, bpm: None, mark: None, cuts: Vec::new(), markers: Vec::new() });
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

    pub fn pick_split_song(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Choose the folder with a song's pieces");
        let start = root().join("pieces");
        if start.is_dir() {
            dialog = dialog.set_directory(start);
        }
        if let Some(folder) = dialog.pick_folder() {
            self.import([folder]);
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

    /// How a clip's beats line up with a mix at this tempo.
    fn step_at(&self, clip: &Clip, tempo: f64) -> Step {
        match self.media(clip.media).and_then(|m| m.bpm) {
            Some(bpm) if clip.matched => Step::matched(bpm, tempo),
            Some(bpm) => Step::own(bpm, tempo),
            None => Step { song: 1, mix: 1.0 },
        }
    }

    pub fn step(&self, clip: &Clip) -> Step {
        self.step_at(clip, self.tempo())
    }

    pub fn end_of(&self, clip: &Clip) -> f64 {
        clip.end(self.step(clip))
    }

    pub fn end(&self) -> f64 {
        self.project.edit.clips.iter().map(|c| self.end_of(c)).fold(0.0, f64::max)
    }

    pub fn set_tempo(&mut self, tempo: f64) {
        let old = self.tempo();
        let steps: HashMap<u64, (Step, Step)> = self.project.edit.clips.iter().map(|c| (c.id, (self.step_at(c, old), self.step_at(c, tempo)))).collect();
        if steps.values().any(|(a, b)| a != b) {
            edit::refit(&mut self.project.edit.clips, |c| steps[&c.id].0, |c| steps[&c.id].1);
            // Clips changed length, so the marks are no longer over the same sound.
            if !self.project.edit.marks.is_empty() {
                self.project.edit.marks.clear();
                self.say("The marks were cleared, because the new tempo changed the length of some clips");
            }
        }
        self.project.edit.tempo = Some(tempo);
        self.project.edit.tempo_chosen = true;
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
        let stems = std::array::from_fn(|i| source.stems[i] && song.has(Part::ALL[i].stem()));
        let (first, beats) = match self.media(source.media)?.mark {
            Some((from, to)) if !self.snap_bars => {
                let all: Vec<usize> = (0..song.beats.beats.len() - 1).collect();
                piece::fit(song, &all, from, to, 1)?
            }
            Some((from, to)) => piece::fit(song, lines, from, to, 4)?,
            None => piece::fit(song, lines, 0.0, song.beats.duration, 4)?,
        };
        let clip = Clip { id: 0, media: source.media, first, beats, stems, matched: false, at: 0.0, track: 0, volume: 0.0, fade_in: 0.0, fade_out: 0.0 };
        stems.contains(&true).then_some(clip)
    }

    /// How much faster this clip plays than the song does by itself.
    pub fn speed(&self, clip: &Clip) -> f64 {
        self.media(clip.media).filter(|_| clip.matched).and_then(|m| m.bpm).map_or(1.0, |bpm| grid::speed(bpm, self.tempo()))
    }

    /// Bends clips to the mix's speed and key, or lets them play as recorded.
    pub fn set_matched(&mut self, ids: &[u64], on: bool) {
        let old: HashMap<u64, Step> = self.project.edit.clips.iter().map(|c| (c.id, self.step(c))).collect();
        self.project.edit.clips.iter_mut().filter(|c| ids.contains(&c.id)).for_each(|c| c.matched = on);
        let new: HashMap<u64, Step> = self.project.edit.clips.iter().map(|c| (c.id, self.step(c))).collect();
        edit::refit(&mut self.project.edit.clips, |c| old[&c.id], |c| new[&c.id]);
    }

    /// Has the project keep to this song's tempo and key, so it plays as it is.
    pub fn follow_song(&mut self, media: u64) {
        let Some((tempo, key)) = self.loaded(media).map(|l| (l.song.bpm, l.song.key)) else { return };
        self.set_tempo(tempo);
        self.project.edit.tempo_chosen = false;
        self.project.edit.key = Some(key);
    }

    /// The clips a source would make at the start of the mix, without the
    /// parts of the song to leave out, and how long they are together.
    pub fn clips_of(&self, source: Source) -> (Vec<Clip>, f64) {
        let (Some(clip), Some(l), Some(media)) = (self.clip_of(source), self.loaded(source.media), self.media(source.media)) else { return (Vec::new(), 0.0) };
        let step = Step::own(l.song.bpm, self.project.edit.tempo.unwrap_or(l.song.bpm));
        let mut marks = Vec::new();
        for (from, to) in &media.cuts {
            // To the song's own bars or beats.
            let into = |t: f64| self.snap(l.beat_at(t) - clip.first as f64).min(clip.beats as f64) * step.mix;
            edit::mark(&mut marks, Mark { from: into(*from), to: into(*to), track: None });
        }
        let mut clips = vec![clip];
        // They're numbered when they're added.
        edit::cut_out(&mut clips, &marks, true, false, |_| step, &mut 0);
        let len = clips.iter().map(|c| c.end(step)).fold(0.0, f64::max);
        (clips, len)
    }

    /// The first song placed sets the project's tempo and key, unless they've
    /// been set. After that they only change if asked to.
    fn settle_sound(&mut self, media: u64) {
        let Some(song) = self.loaded(media).map(|l| (l.song.bpm, l.song.key)) else { return };
        self.project.edit.tempo.get_or_insert(song.0);
        self.project.edit.key.get_or_insert(song.1);
    }

    /// Puts a source on a track, over whatever is there.
    pub fn place(&mut self, source: Source, at: f64, track: usize) {
        let clips = self.clips_of(source).0;
        if clips.is_empty() {
            self.complain(if source.stems.contains(&true) { "Mark at least one bar of the song to use" } else { "Switch on at least one piece of the song" });
            return;
        }
        self.settle_sound(source.media);
        self.add_tracks(track + 1);
        self.add_clips(clips.into_iter().map(|c| Clip { at: at + c.at, track, ..c }).collect());
        if edit::clashes(&self.project.edit.clips, |c| self.step(c)) {
            self.say("These songs overlap, each at its own speed. To line up their beats, select the clips and switch on Match the mix");
        }
    }

    /// Puts a source at this beat on the first track with room for it.
    pub fn place_free(&mut self, source: Source, at: f64) {
        let end = at + self.clips_of(source).1;
        let free = |t: usize| !self.project.edit.clips.iter().any(|c| c.track == t && c.at < end - 1e-4 && self.end_of(c) > at + 1e-4);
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
        let step = self.steps();
        edit::cover(&mut self.project.edit.clips, &self.selected, step, &mut self.project.next_id);
    }

    fn steps(&self) -> impl Fn(&Clip) -> Step + use<> {
        let bpms: HashMap<u64, Option<f64>> = self.project.edit.media.iter().map(|m| (m.id, m.bpm)).collect();
        let tempo = self.tempo();
        move |c| match bpms.get(&c.media).copied().flatten() {
            Some(bpm) if c.matched => Step::matched(bpm, tempo),
            Some(bpm) => Step::own(bpm, tempo),
            None => Step { song: 1, mix: 1.0 },
        }
    }

    /// The mark between two places, at least one bar or beat long.
    pub fn mark_between(&self, a: f64, b: f64, track: Option<usize>) -> Mark {
        let (from, to) = (a.min(b), a.max(b));
        let least = if self.snap_bars { 4.0 } else { 1.0 };
        Mark { from, to: to.max(from + least), track }
    }

    /// The song at the top, if that's what was used last.
    fn top_media(&self) -> Option<u64> {
        self.source.filter(|s| self.on_top && self.loaded(s.media).is_some()).map(|s| s.media)
    }

    pub fn song_mut(&mut self, id: u64) -> Option<&mut Media> {
        self.project.edit.media.iter_mut().find(|m| m.id == id)
    }

    /// Goes to a place in the song at the top, and plays on from there if it's
    /// playing.
    pub fn go_to_top(&mut self, at: f64) {
        self.on_top = true;
        self.top.at = at;
        if let (Some(source), Some((What::Media(_), _))) = (self.source, self.player.position()) {
            self.listen(source, at);
        }
    }

    /// Starts a part to cut out.
    fn cut_from(&mut self) {
        if self.top_media().is_some() {
            self.top.cut_from = Some(self.top.at);
        } else {
            self.mark_from = Some(self.snap(self.playhead));
        }
    }

    /// Drops a marker exactly at the playhead, to find the place again.
    fn drop_marker(&mut self) {
        let id = self.new_id();
        let dropped = match self.top_media() {
            Some(media) => {
                let at = self.top.at;
                self.song_mut(media).and_then(|m| markers::drop_at(&mut m.markers, id, at))
            }
            None => markers::drop_at(&mut self.project.edit.markers, id, self.playhead),
        };
        self.say(match dropped {
            Some(name) => format!("Dropped {name}. Double-click it to give it a name"),
            None => "There's already a marker here".into(),
        });
    }

    /// Goes to the marker after the playhead, or before it.
    fn go_to_marker(&mut self, next: bool) {
        let top = self.top_media();
        // While playing, "before" means the one before the one just passed.
        let second = if top.is_some() { 1.0 } else { self.tempo() / 60.0 };
        let slack = if self.player.position().is_some() { second } else { 0.01 };
        let (markers, now) = match top.and_then(|id| self.media(id)) {
            Some(media) => (&media.markers, self.top.at),
            None => (&self.project.edit.markers, self.playhead),
        };
        let found = if next { markers.iter().find(|m| m.at > now + 0.01) } else { markers.iter().rev().find(|m| m.at < now - slack) };
        match found.map(|m| m.at) {
            Some(at) if top.is_some() => self.go_to_top(at),
            Some(at) => self.show_place(at),
            None => self.say(if next { "No markers after this" } else { "No markers before this" }),
        }
    }

    /// Moves the playhead somewhere, and scrolls there if it's out of sight.
    pub fn show_place(&mut self, at: f64) {
        self.move_playhead(at);
        let x = at as f32 * self.zoom - self.scroll.x;
        if x < 0.0 || x > self.view.x - 10.0 {
            self.scroll.x = (at as f32 * self.zoom - self.view.x * 0.25).max(0.0);
        }
    }

    /// Marks from where a part to cut out was started up to the playhead.
    fn cut_to(&mut self) {
        if let (Some(media), Some(from)) = (self.top_media(), self.top.cut_from) {
            let to = self.top.at;
            self.top.cut_from = None;
            if let Some(m) = self.song_mut(media).filter(|_| (to - from).abs() > 0.05) {
                m.cut(from, to);
            }
            return;
        }
        let Some(from) = self.mark_from.take() else {
            return self.say("Press I where the part to cut out starts, then O where it ends");
        };
        let new = self.mark_between(from, self.snap(self.playhead), None);
        edit::mark(&mut self.project.edit.marks, new);
    }

    fn cut_out(&mut self, close: bool) {
        let marks = std::mem::take(&mut self.project.edit.marks);
        let step = self.steps();
        edit::cut_out(&mut self.project.edit.clips, &marks, close, self.snap_bars, step, &mut self.project.next_id);
        if close {
            edit::shift_markers(&mut self.project.edit.markers, &marks);
        }
        self.mark_from = None;
        let what = if marks.len() == 1 { "the marked part".into() } else { format!("{} marked parts", marks.len()) };
        self.say(format!("Cut out {what}. Ctrl+Z brings it back"));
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
        edit.marks.retain(|m| m.track != Some(track));
        edit.marks.iter_mut().filter_map(|m| m.track.as_mut()).filter(|t| **t > track).for_each(|t| *t -= 1);
    }

    /// Cuts one clip in two.
    pub fn split(&mut self, id: u64, at: f64) -> bool {
        let Some(i) = self.project.edit.clips.iter().position(|c| c.id == id) else { return false };
        let clip = &self.project.edit.clips[i];
        let Some((a, b)) = clip.split(at, self.step(clip), self.project.next_id) else { return false };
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
            Command::CutOut | Command::CutOutSilent => !self.project.edit.marks.is_empty(),
            Command::ClearMarks => !self.project.edit.marks.is_empty() || self.mark_from.is_some(),
            Command::DropMarker => true,
            Command::NextMarker | Command::PreviousMarker => {
                let markers = self.top_media().and_then(|id| self.media(id)).map_or(&self.project.edit.markers, |m| &m.markers);
                !markers.is_empty()
            }
            Command::CutFrom | Command::CutTo => self.top_media().is_some() || !self.project.edit.clips.is_empty(),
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
                let first = self.clipboard.iter().map(|c| c.at).fold(f64::MAX, f64::min);
                let at = self.snap(self.playhead);
                let known = |c: &&Clip| self.media(c.media).is_some();
                let clips: Vec<Clip> = self.clipboard.iter().filter(known).map(|c| Clip { at: c.at - first + at, ..c.clone() }).collect();
                self.add_tracks(clips.iter().map(|c| c.track + 1).max().unwrap_or(0));
                self.add_clips(clips);
            }
            Command::Duplicate => {
                let from = chosen.iter().map(|c| c.at).fold(f64::MAX, f64::min);
                let to = chosen.iter().map(|c| self.end_of(c)).fold(0.0, f64::max);
                // Straight after if there's room, or else at the end.
                let same = || self.project.edit.clips.iter().filter(|c| chosen.iter().any(|d| d.track == c.track));
                let taken = same().any(|c| c.at < to + to - from - 1e-4 && self.end_of(c) > to + 1e-4);
                let at = if taken { same().map(|c| self.end_of(c)).fold(to, f64::max) } else { to };
                self.add_clips(chosen.iter().map(|c| Clip { at: c.at - from + at, ..c.clone() }).collect());
            }
            Command::Delete | Command::CloseGap => {
                self.project.edit.clips.retain(|c| !self.selected.contains(&c.id));
                if command == Command::CloseGap {
                    let gaps: Vec<(usize, f64, f64)> = chosen.iter().map(|c| (c.track, c.at, self.end_of(c) - c.at)).collect();
                    for c in &mut self.project.edit.clips {
                        c.at -= gaps.iter().filter(|(track, at, _)| *track == c.track && *at < c.at).map(|(_, _, len)| len).sum::<f64>();
                    }
                }
                self.selected.clear();
            }
            Command::SelectAll => self.selected = self.project.edit.clips.iter().map(|c| c.id).collect(),
            Command::DropMarker => self.drop_marker(),
            Command::NextMarker | Command::PreviousMarker => self.go_to_marker(command == Command::NextMarker),
            Command::CutFrom => self.cut_from(),
            Command::CutTo => self.cut_to(),
            Command::CutOut | Command::CutOutSilent => self.cut_out(command == Command::CutOut),
            Command::ClearMarks => {
                self.project.edit.marks.clear();
                self.mark_from = None;
            }
            Command::Split => {
                // The selected clips at the playhead, or every clip there.
                let at = self.playhead;
                let under = |c: &&Clip| c.at < at && at < self.end_of(c);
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
        // With nothing on the timeline, the next song sets the tempo and key
        // afresh: one that's gone shouldn't have a say in how it plays.
        if self.project.edit.clips.is_empty() && self.drag.is_none() {
            self.project.edit.key = None;
            if !self.project.edit.tempo_chosen {
                self.project.edit.tempo = None;
            }
        }
        let edit = &self.project.edit;
        self.selected.retain(|id| edit.clips.iter().any(|c| c.id == *id));
        if self.drag.is_some() || self.project.edit == self.committed || self.ctx.input(|i| i.pointer.any_down()) || self.ctx.text_edit_focused() {
            return;
        }
        self.undo.push(std::mem::replace(&mut self.committed, self.project.edit.clone()));
        self.redo.clear();
        self.save();
    }

    fn save(&mut self) -> bool {
        let saved = self.project.save(&self.file);
        if let Err(e) = &saved {
            self.complain(format!("{e:#}"));
        }
        saved.is_ok()
    }

    /// Everything's saved as it's changed, but it's good to be sure.
    pub fn save_now(&mut self) {
        if self.save() {
            self.say(format!("Saved {}. Changes are also saved as you make them", self.name()));
        }
    }

    pub fn ask_save_as(&mut self) {
        if self.songs.values().any(|s| matches!(s, State::Waiting | State::Preparing(..))) {
            return self.say("Wait until the songs have finished loading, then save a copy");
        }
        let folder = self.dir().parent().map_or(self.dir(), Path::to_path_buf);
        let name = (2..).map(|n| format!("{} {n}", self.name())).find(|name| !folder.join(name).exists()).unwrap_or_default();
        self.save_as = Some(SaveAs { name, folder, copying: false, problem: None });
    }

    /// Copies the project in the background, then opens the copy.
    pub fn start_save_as(&mut self) {
        let dir = self.dir();
        let Some(to) = &mut self.save_as else { return };
        (to.copying, to.problem) = (true, None);
        let (folder, name) = (to.folder.clone(), to.name.clone());
        let (edit, next_id) = (self.project.edit.clone(), self.project.next_id);
        self.in_background(move || Msg::Copied(project::save_as(edit, next_id, &dir, &folder, &name).map_err(|e| format!("{e:#}"))));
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
                // At its own speed, a song is left just as it was recorded.
                (Some(l), Some(key)) if c.matched && edit.match_keys => l.song.key.shift_to(&key),
                _ => 0.0,
            };
            let tempo = match loaded {
                Some(l) if !c.matched => l.song.bpm,
                _ => self.tempo(),
            };
            for sound in sounds {
                spans.push(Span {
                    media: c.media,
                    sound,
                    first: c.first,
                    beats: c.beats,
                    at: c.at,
                    len: c.len(self.step(c)),
                    tempo,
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
        } else if self.on_top || self.project.edit.clips.is_empty() {
            match self.source {
                Some(source) => self.listen(source, self.top.at),
                None => self.say("Drag a song onto the timeline to start"),
            }
        } else {
            self.play_when_ready = true;
        }
    }

    fn play(&mut self) {
        if self.playhead + 0.1 >= self.end() {
            self.playhead = 0.0;
        }
        if let Err(e) = self.player.play_mix(self.frame()) {
            self.complain(e);
        }
    }

    pub fn move_playhead(&mut self, beat: f64) {
        self.on_top = false;
        self.playhead = beat.max(0.0);
        if self.player.position().is_some_and(|(w, _)| w == What::Mix) {
            self.player.jump(self.frame());
        }
    }

    /// Forgets where things were in the last song at the top, if it's another.
    pub fn look_at(&mut self, media: u64) {
        if self.top.media != media {
            self.top = Top { media, ..Default::default() };
        }
    }

    /// Plays a source by itself, from this second to the end of its mark, or
    /// of the song if that's past the mark.
    pub fn listen(&mut self, source: Source, from: f64) {
        let Some(loaded) = self.loaded(source.media).cloned() else { return };
        let mark = self.media(source.media).and_then(|m| m.mark);
        let to = mark.map_or(f64::MAX, |(_, to)| to);
        let to = if from < to { to } else { f64::MAX };
        // From the start again if it had reached the end.
        let from = if from + 0.1 < loaded.seconds() { from } else { 0.0 };
        self.play_when_ready = false;
        self.on_top = true;
        self.look_at(source.media);
        self.top.at = from;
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
        let start = (self.end() / 4.0).ceil() * 4.0;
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
            self.project.edit.marks.clear();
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
                matched: true,
                at: start + p.at as f64,
                track: base + lanes.iter().position(|l| *l == (p.media, p.part)).unwrap_or(0),
                volume: p.volume,
                fade_in: 0.0,
                fade_out: 0.0,
            })
            .collect();
        self.add_clips(clips);
        self.selected.clear();
        self.move_playhead(start);
        self.say("Done. Every part is a clip you can move, cut or remove");
    }

    // Each frame

    fn take_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Preparing(id, split) => {
                    self.songs.insert(id, State::Preparing(Instant::now(), split));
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
                Msg::Copied(Ok(file)) => {
                    self.save_as = None;
                    self.open_next = Some(file);
                }
                Msg::Copied(Err(why)) => {
                    if let Some(to) = &mut self.save_as {
                        (to.copying, to.problem) = (false, Some(why));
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
        if self.ctx.text_edit_focused() || self.drag.is_some() || self.marking.is_some() || self.auto.is_some() || self.save_as.is_some() {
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
            (ctrl | shift, Key::M, Command::PreviousMarker),
            (shift, Key::M, Command::NextMarker),
            (none, Key::M, Command::DropMarker),
            (none, Key::I, Command::CutFrom),
            (none, Key::O, Command::CutTo),
            (shift, Key::Enter, Command::CutOutSilent),
            (none, Key::Enter, Command::CutOut),
        ] {
            if pressed(modifiers, key) {
                self.run(command);
            }
        }
        if pressed(ctrl | shift, Key::S) {
            self.ask_save_as();
        }
        if pressed(ctrl, Key::S) {
            self.save_now();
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
        if pressed(none, Key::X) {
            self.tool = Tool::Mark;
        }
        if (self.mark_from.is_some() || self.top.cut_from.is_some()) && pressed(none, Key::Escape) {
            self.mark_from = None;
            self.top.cut_from = None;
        }
        if pressed(none, Key::Home) {
            self.move_playhead(0.0);
            self.scroll.x = 0.0;
        }
        if pressed(none, Key::End) {
            self.move_playhead(self.end());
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
        let t = match self.player.position() {
            Some((What::Mix, t)) => t,
            Some((What::Media(id), t)) => {
                if id == self.top.media {
                    self.top.at = t;
                }
                return;
            }
            None => return,
        };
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
        let busy = self.songs.values().any(|s| matches!(s, State::Preparing(..))) || self.engine.missing > 0 || self.saving || self.arranging || self.save_as.as_ref().is_some_and(|s| s.copying);
        if self.player.position().is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(16));
        } else if busy || self.meter > 0.001 {
            self.ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
