//! Projects on disk: a folder with the project file, and in `Media` a folder
//! for each song with a copy of it and the pieces it was split into.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::{Context, Result, bail};
use rusty_mixer::{
    piece,
    plan::Part,
    song::Song,
};
use serde::{Deserialize, Serialize};

use crate::{
    edit::{Edit, MUSIC, Stems, Track},
    wave::Peaks,
};

pub const EXTENSION: &str = "rmix";
const VERSION: u32 = 1;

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
        let project: Project = serde_json::from_str(&text).with_context(|| format!("{} isn't a rusty-mixer project", file.display()))?;
        if project.version > VERSION {
            bail!("{} was made by a newer rusty-mixer", file.display());
        }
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
        fs::copy(origin, &part).with_context(|| format!("can't copy {}", origin.display()))?;
        fs::rename(part, file)?;
    }
    let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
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
        let song = Path::new("C:/music/a.b.mp3");
        let first = place_for(&dir, song, &[]);
        assert_eq!(first, Path::new("Media/a.b/a.b.mp3"));
        assert_eq!(place_for(&dir, song, &[&first]), Path::new("Media/a.b (2)/a.b.mp3"));
        fs::remove_dir_all(root).unwrap();
    }
}
