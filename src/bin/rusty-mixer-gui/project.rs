//! Projects on disk: a folder with the project file, and in `Media` a folder
//! for each song with a copy of it and the pieces it was split into.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::{Context, Result, bail};
use rusty_mixer::{
    audio::{self, Audio, RATE},
    piece,
    plan::Part,
    song::{NO_VOCALS, STEMS, Song, piece_file},
};
use serde::{Deserialize, Serialize};

use crate::{
    edit::{Edit, MUSIC, Stems, Track},
    wave::Peaks,
};

pub const EXTENSION: &str = "rmix";
/// 2: clips can be at their own speed, so they needn't be on a beat of the mix.
const VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
pub struct Project {
    version: u32,
    /// Never used again, so everything in the project has its own.
    pub next_id: u64,
    pub edit: Edit,
}

impl Project {
    fn new() -> Project {
        let tracks = (1..=4).map(|n| Track::new(format!("Track {n}"))).collect();
        Project { version: VERSION, next_id: 1, edit: Edit { match_keys: true, tracks, ..Default::default() } }
    }

    /// Starts a project in a new folder, and returns its file.
    pub fn create(folder: &Path, name: &str) -> Result<PathBuf> {
        let name = name.trim();
        if name.is_empty() || name.ends_with('.') || name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']) {
            bail!("\"{name}\" can't be used as a folder name");
        }
        let dir = folder.join(name);
        if dir.exists() {
            bail!("there's already a \"{name}\" in {}", folder.display());
        }
        fs::create_dir_all(dir.join("Media")).with_context(|| format!("can't make {}", dir.display()))?;
        let file = dir.join(format!("{name}.{EXTENSION}"));
        Project::new().save(&file)?;
        Ok(file)
    }

    pub fn open(file: &Path) -> Result<Project> {
        let text = fs::read_to_string(file).with_context(|| format!("can't open {}", file.display()))?;
        let mut project: Project = serde_json::from_str(&text).with_context(|| format!("{} isn't a rusty-mixer project", file.display()))?;
        if project.version > VERSION {
            bail!("{} was made by a newer rusty-mixer", file.display());
        }
        project.version = VERSION;
        Ok(project)
    }

    /// Saves beside the old file and then takes its place, so a crash can't
    /// leave half a project.
    pub fn save(&self, file: &Path) -> Result<()> {
        let new = file.with_extension("saving");
        let save = || -> std::io::Result<()> {
            fs::write(&new, serde_json::to_string_pretty(self)?)?;
            fs::rename(&new, file)
        };
        save().with_context(|| format!("can't save {}", file.display()))
    }
}

/// Makes a separate copy of the project in `dir`, with its songs, in a new
/// folder. Returns its file.
pub fn save_as(edit: Edit, next_id: u64, dir: &Path, folder: &Path, name: &str) -> Result<PathBuf> {
    let file = Project::create(folder, name)?;
    let new = file.parent().context("the project has no folder")?.to_path_buf();
    let copy = || -> Result<()> {
        for media in edit.media.iter().filter_map(|m| m.file.parent()) {
            fs::create_dir_all(new.join(media))?;
            for entry in fs::read_dir(dir.join(media)).with_context(|| format!("can't read {}", dir.join(media).display()))? {
                let from = entry?.path();
                if from.is_file() {
                    fs::copy(&from, new.join(media).join(from.file_name().unwrap_or_default())).with_context(|| format!("can't copy {}", from.display()))?;
                }
            }
        }
        Project { version: VERSION, next_id, edit: edit.clone() }.save(&file)
    };
    if let Err(e) = copy() {
        // Only what was just made here: `create` never uses a folder that's there.
        let _ = fs::remove_dir_all(&new);
        return Err(e);
    }
    Ok(file)
}

/// Projects opened lately, newest first.
pub struct Recent(PathBuf);

impl Recent {
    pub fn new(root: &Path) -> Recent {
        Recent(root.join(".cache").join("recent.json"))
    }

    pub fn list(&self) -> Vec<PathBuf> {
        let text = fs::read_to_string(&self.0).unwrap_or_default();
        let all: Vec<PathBuf> = serde_json::from_str(&text).unwrap_or_default();
        all.into_iter().filter(|p| p.is_file()).collect()
    }

    /// Only a convenience, so it doesn't matter if this fails.
    pub fn add(&self, file: &Path) {
        let mut all = self.list();
        all.retain(|p| p != file);
        all.insert(0, file.to_path_buf());
        all.truncate(8);
        if let Ok(text) = serde_json::to_string(&all) {
            let _ = fs::create_dir_all(self.0.parent().unwrap_or(Path::new(".")));
            let _ = fs::write(&self.0, text);
        }
    }
}

/// Where a new song goes, relative to the project: a folder of its own.
pub fn place_for(dir: &Path, origin: &Path, taken: &[&Path]) -> PathBuf {
    let name = origin.file_stem().unwrap_or_default().to_string_lossy();
    let name = name.trim_end_matches(['.', ' ']);
    let folders = (1..).map(|n| if n == 1 { name.to_string() } else { format!("{name} ({n})") });
    let folder = folders.map(|f| Path::new("Media").join(f)).find(|f| !dir.join(f).exists() && !taken.iter().any(|t| t.starts_with(f)));
    folder.unwrap_or_default().join(origin.file_name().unwrap_or_default())
}

/// A song that's been split before, by this program: a folder with its pieces.
pub struct Split {
    pub dir: PathBuf,
    pub name: String,
}

impl Split {
    /// From that folder, or any file of the song in it.
    pub fn find(path: &Path) -> Option<Split> {
        let whole = |dir: &Path, name: &str| {
            let all = !name.is_empty() && STEMS.iter().all(|stem| piece_file(dir, name, stem).is_file());
            all.then(|| Split { dir: dir.to_path_buf(), name: name.into() })
        };
        let without = |file: &Path| {
            let name = file.file_stem()?.to_str()?.to_string();
            let song = STEMS.iter().chain([&NO_VOCALS]).find_map(|stem| name.strip_suffix(&format!(" - {stem}")));
            Some(song.unwrap_or(&name).to_string())
        };
        if path.is_dir() {
            let files = fs::read_dir(path).ok()?.flatten().map(|f| f.path());
            return files.filter_map(|f| without(&f)).find_map(|name| whole(path, &name));
        }
        whole(path.parent()?, &without(path)?)
    }

    /// The song itself, or where it would be if only the pieces were kept.
    pub fn original(&self) -> PathBuf {
        let files = fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|f| f.path());
        let song = |f: &PathBuf| {
            let music = f.extension().and_then(|e| e.to_str()).is_some_and(|e| crate::MUSIC_FILES.contains(&e.to_lowercase().as_str()));
            music && f.file_stem().is_some_and(|s| s == self.name.as_str())
        };
        files.into_iter().find(song).unwrap_or_else(|| self.dir.join(format!("{}.wav", self.name)))
    }

    /// Puts the song back together, for when only the pieces were kept.
    fn rebuild(&self) -> Result<Audio> {
        let apart = [NO_VOCALS, "vocals"];
        let parts: &[&str] = if piece_file(&self.dir, &self.name, NO_VOCALS).is_file() { &apart } else { &STEMS };
        let mut samples: Vec<f32> = Vec::new();
        for part in parts {
            let more = audio::read_stem(&piece_file(&self.dir, &self.name, part))?;
            samples.resize(samples.len().max(more.len()), 0.0);
            samples.iter_mut().zip(more).for_each(|(s, m)| *s += m);
        }
        Ok(Audio { samples, channels: 2, rate: RATE })
    }

    /// Copies the pieces beside a copy of the song.
    fn copy_to(&self, dir: &Path, name: &str) -> Result<()> {
        for stem in STEMS.iter().chain([&NO_VOCALS]) {
            let (from, to) = (piece_file(&self.dir, &self.name, stem), piece_file(dir, name, stem));
            if from.is_file() && !to.exists() {
                let part = to.with_extension("copying");
                fs::copy(&from, &part).and_then(|_| fs::rename(&part, &to)).with_context(|| format!("can't copy {}", from.display()))?;
            }
        }
        Ok(())
    }
}

/// A song ready to use.
pub struct Loaded {
    pub song: Song,
    /// The project's copy of the song as it was imported.
    pub original: PathBuf,
    /// The shape of each piece it has.
    pub peaks: [Option<Peaks>; 4],
    /// The beats that start a bar.
    pub lines: Vec<usize>,
}

impl Loaded {
    pub fn seconds(&self) -> f64 {
        self.song.beats.duration
    }

    /// Which beat this second of the song is at, part way between two if so.
    pub fn beat_at(&self, seconds: f64) -> f64 {
        let beats = &self.song.beats.beats;
        let i = beats.partition_point(|b| *b <= seconds).clamp(1, beats.len() - 1);
        (i - 1) as f64 + (seconds - beats[i - 1]) / (beats[i] - beats[i - 1])
    }

    /// These pieces together. The usual ones come from the original, which is
    /// cleaner than adding them up.
    pub fn sound(&self, stems: Stems) -> Result<Vec<f32>> {
        if self.song.whole() && stems == MUSIC {
            return self.song.instrumental(&self.original);
        }
        let stems: Vec<&str> = Part::ALL.iter().zip(stems).filter(|(_, on)| *on).map(|(p, _)| p.stem()).collect();
        self.song.only(&stems)
    }

    /// The lowest and highest of these pieces over a fraction `a..b` of the
    /// song.
    pub fn shape(&self, stems: Stems, a: f32, b: f32) -> [f32; 2] {
        let on = self.peaks.iter().zip(stems).filter(|(_, on)| *on).filter_map(|(p, _)| p.as_ref());
        on.map(|p| p.over(a, b)).fold([0.0, 0.0], |[lo, hi], [l, h]| [lo.min(l).max(-1.0), hi.max(h).min(1.0)])
    }
}

/// Gets a song ready: copies it into the project, splits it and saves the
/// pieces beside it, with a voice-free copy of the whole song. Whatever has been done before is used as it is.
pub fn load(file: &Path, origin: &Path, root: &Path) -> Result<Loaded> {
    // One at a time: splitting uses the whole graphics card.
    static BUSY: Mutex<()> = Mutex::new(());
    let _busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let dir = file.parent().context("the song has no folder")?;
    if !file.is_file() {
        fs::create_dir_all(dir)?;
        let part = file.with_extension("copying");
        match Split::find(origin) {
            Some(split) if !origin.exists() => audio::write_wav(&part, &split.rebuild()?)?,
            _ => _ = fs::copy(origin, &part).with_context(|| format!("can't copy {}", origin.display()))?,
        }
        fs::rename(part, file)?;
    }
    let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    // Split somewhere else before: use those pieces.
    if let (None, Some(split)) = (Split::find(file), Split::find(origin)) {
        split.copy_to(dir, &name)?;
    }
    let song = match Song::from_pieces(dir, &name)? {
        Some(song) => song,
        None => {
            let song = Song::load(file, root)?;
            if song.whole() {
                song.write_pieces(dir, &name)?;
            }
            song
        }
    };
    song.write_instrumental(file, dir, &name)?;
    let lines = piece::bar_lines(&song);
    if lines.is_empty() {
        bail!("couldn't find the bars in {name}");
    }
    let peaks = std::thread::scope(|scope| {
        let jobs = Part::ALL.map(|part| {
            let song = &song;
            scope.spawn(move || song.has(part.stem()).then(|| song.stem(part.stem()).map(|s| Peaks::of(&s))).transpose())
        });
        jobs.map(|job| job.join().unwrap_or(Ok(None)))
    });
    let [a, b, c, d] = peaks;
    Ok(Loaded { song, original: file.to_path_buf(), peaks: [a?, b?, c?, d?], lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_songs_are_found_from_any_of_their_files() {
        let dir = std::env::temp_dir().join(format!("rusty-mixer-split-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let sound = |v: f32| Audio { samples: vec![v; 8], channels: 2, rate: RATE };
        for (i, stem) in STEMS.iter().enumerate() {
            assert!(Split::find(&dir).is_none(), "not all there yet");
            audio::write_wav(&piece_file(&dir, "a - b", stem), &sound(0.1 * (i + 1) as f32)).unwrap();
        }
        for path in [dir.clone(), piece_file(&dir, "a - b", "bass"), piece_file(&dir, "a - b", NO_VOCALS), dir.join("a - b.mp3")] {
            assert_eq!(Split::find(&path).unwrap().name, "a - b", "{}", path.display());
        }
        assert!(Split::find(&dir.join("other.mp3")).is_none());
        let split = Split::find(&dir).unwrap();
        assert_eq!(split.original(), dir.join("a - b.wav"));
        assert!((split.rebuild().unwrap().samples[0] - 1.0).abs() < 1e-6);
        fs::write(dir.join("a - b.mp3"), "").unwrap();
        assert_eq!(split.original(), dir.join("a - b.mp3"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn projects_come_back_as_saved() {
        let root = std::env::temp_dir().join(format!("rusty-mixer-project-{}", std::process::id()));
        let file = Project::create(&root, "My mix").unwrap();
        assert!(root.join("My mix/Media").is_dir());
        assert!(Project::create(&root, "My mix").is_err(), "never over another");
        assert!(Project::create(&root, "a/b").is_err());
        let mut project = Project::open(&file).unwrap();
        project.edit.tempo = Some(101.5);
        project.edit.tracks[2].name = "Drums".into();
        project.save(&file).unwrap();
        assert!(Project::open(&file).unwrap().edit == project.edit);

        let dir = root.join("My mix");
        // A copy has the songs too, and changing it leaves the first alone.
        let media = |id, file: &str| crate::edit::Media { id, name: "a".into(), file: file.into(), origin: "a.mp3".into(), color: 0, bpm: None, mark: None, cuts: Vec::new(), markers: Vec::new() };
        fs::create_dir_all(dir.join("Media/a")).unwrap();
        fs::write(dir.join("Media/a/a.mp3"), "sound").unwrap();
        let mut with_song = project.edit.clone();
        with_song.media.push(media(1, "Media/a/a.mp3"));
        let copy = save_as(with_song.clone(), 7, &dir, &root, "Second").unwrap();
        assert_eq!(fs::read_to_string(root.join("Second/Media/a/a.mp3")).unwrap(), "sound");
        let opened = Project::open(&copy).unwrap();
        assert!(opened.edit == with_song && opened.next_id == 7);
        assert!(Project::open(&file).unwrap().edit == project.edit);
        assert!(save_as(with_song.clone(), 7, &dir, &root, "Second").is_err(), "never over another");
        assert!(copy.is_file(), "nor does failing remove it");
        with_song.media.push(media(2, "Media/gone/b.mp3"));
        assert!(save_as(with_song, 7, &dir, &root, "Third").is_err());
        assert!(!root.join("Third").exists(), "no half copies");

        let song = Path::new("C:/music/a.b.mp3");
        let first = place_for(&dir, song, &[]);
        assert_eq!(first, Path::new("Media/a.b/a.b.mp3"));
        assert_eq!(place_for(&dir, song, &[&first]), Path::new("Media/a.b (2)/a.b.mp3"));
        fs::remove_dir_all(root).unwrap();
    }
}
