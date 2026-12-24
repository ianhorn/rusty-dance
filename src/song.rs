//! A song split into stems, with its beats. Results are cached per file,
//! because splitting is the slow part.

use std::{
    collections::HashMap,
    fs,
    io::IsTerminal,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{audio, grid, key::Key, mix::{limit, rms_db}};

/// What a song is split into, as the files are named.
pub const STEMS: [&str; 4] = ["drums", "bass", "other", "vocals"];

/// What the voice-free copy saved with them is called.
pub const NO_VOCALS: &str = "no vocals";

#[derive(Clone, Serialize, Deserialize)]
pub struct Beats {
    pub duration: f64,
    /// Every beat, in seconds.
    pub beats: Vec<f64>,
    /// The first beat of every bar, in seconds.
    pub downbeats: Vec<f64>,
}

/// Kept inside each saved piece, so it can be mixed in time and in key
/// whatever the file is called and wherever it goes.
#[derive(Serialize, Deserialize)]
struct Note {
    stem: String,
    key: Key,
    beats: Beats,
}

#[derive(Clone)]
pub struct Song {
    pub name: String,
    /// The sound of each stem. A saved piece loaded on its own has only one.
    files: HashMap<&'static str, PathBuf>,
    pub beats: Beats,
    /// Beats with detection jitter removed; use these for timing.
    pub grid: Vec<f64>,
    pub bpm: f64,
    pub key: Key,
    /// Loudness of each stem during each beat, in dB.
    pub levels: HashMap<&'static str, Vec<f64>>,
}

impl Song {
    /// Load a song, splitting and analysing it first if that hasn't been done.
    /// A piece saved by [`Song::save_pieces`] is used as it is.
    pub fn load(path: &Path, root: &Path) -> Result<Song> {
        if let Some(piece) = Song::load_piece(path)? {
            return Ok(piece);
        }
        let bytes = fs::read(path).with_context(|| format!("can't open {}", path.display()))?;
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let dir = root.join(".cache").join(format!("{:016x}", hasher.finish()));

        if !dir.join("beats.json").exists() {
            eprintln!("Preparing {name} (only needed once)");
            fs::create_dir_all(&dir)?;
            let source = dir.join("source.wav");
            audio::write_wav(&source, &audio::decode(path)?)?;
            let mut python = Command::new(root.join(".tools/venv/Scripts/python.exe"));
            python.arg(root.join("python/analyze.py")).args([&source, &dir]).env("TORCH_HOME", root.join(".tools/models"));
            // With no terminal to show it (the window), Python writes to a log
            // and opens no console of its own.
            let log = dir.join("analyze.log");
            let quiet = !std::io::stderr().is_terminal();
            if quiet {
                let file = fs::File::create(&log)?;
                python.stdout(file.try_clone()?).stderr(file);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    python.creation_flags(CREATE_NO_WINDOW);
                }
            }
            let status = python.status().context("can't start Python; is .tools/venv set up? See the README")?;
            if !status.success() {
                if quiet {
                    bail!("splitting {name} failed; see {}", log.display());
                }
                bail!("splitting {name} failed");
            }
            fs::remove_file(source)?;
        }
        let beats: Beats = serde_json::from_str(&fs::read_to_string(dir.join("beats.json"))?)?;
        if beats.beats.len() < 32 {
            bail!("couldn't find a steady beat in {name}");
        }

        let mut levels = HashMap::new();
        let mut tonal: Vec<f32> = Vec::new();
        let files = HashMap::from(STEMS.map(|stem| (stem, dir.join(format!("{stem}.wav")))));
        for stem in STEMS {
            let samples = audio::read_stem(&files[stem])?;
            levels.insert(stem, beat_levels(&beats, &samples));
            match stem {
                "bass" => tonal = samples,
                "other" => tonal.iter_mut().zip(&samples).for_each(|(t, s)| *t += s),
                _ => {}
            }
        }
        Ok(Song {
            grid: grid::smooth(&beats.beats),
            bpm: grid::bpm(&beats.beats),
            key: Key::detect(&tonal),
            name,
            files,
            beats,
            levels,
        })
    }

    /// A saved piece on its own, or `None` if this file isn't one.
    fn load_piece(path: &Path) -> Result<Option<Song>> {
        let Some(note) = audio::read_note(path) else { return Ok(None) };
        let Ok(Note { stem, key, beats }) = serde_json::from_str(&note) else { return Ok(None) };
        let Some(stem) = STEMS.into_iter().find(|s| *s == stem) else { return Ok(None) };
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let samples = audio::read_stem(path)?;
        // If it was trimmed since, the beats no longer fit: treat it as new.
        let seconds = samples.len() as f64 / 2.0 / audio::RATE as f64;
        if (seconds - beats.duration).abs() > 0.05 || beats.beats.len() < 32 {
            return Ok(None);
        }
        let mut levels = HashMap::from(STEMS.map(|s| (s, vec![-120.0; beats.beats.len()])));
        levels.insert(stem, beat_levels(&beats, &samples));
        Ok(Some(Song {
            grid: grid::smooth(&beats.beats),
            bpm: grid::bpm(&beats.beats),
            key,
            name,
            files: HashMap::from([(stem, path.to_path_buf())]),
            beats,
            levels,
        }))
    }

    /// Save every piece this song was split into, as "<name> - drums.wav" and
    /// so on, in a new folder called `name`, with a voice-free copy of the
    /// whole song made from `original`.
    pub fn save_pieces(&self, original: &Path, folder: &Path, name: &str) -> Result<PathBuf> {
        let dir = folder.join(name);
        if dir.exists() {
            bail!("{} is already there; choose another name", dir.display());
        }
        fs::create_dir_all(&dir).with_context(|| format!("can't make {}", dir.display()))?;
        self.write_pieces(&dir, name)?;
        self.write_instrumental(original, &dir, name)?;
        Ok(dir)
    }

    /// Save every piece into a folder that's already there.
    pub fn write_pieces(&self, dir: &Path, name: &str) -> Result<()> {
        for stem in STEMS {
            let Some(file) = self.files.get(stem) else { continue };
            let note = Note { stem: stem.into(), key: self.key, beats: self.beats.clone() };
            audio::copy_with_note(file, &piece_file(dir, name, stem), &serde_json::to_string(&note)?)?;
        }
        Ok(())
    }

    /// Save the whole song without its voice as "<name> - no vocals.wav",
    /// unless it's already there.
    pub fn write_instrumental(&self, original: &Path, dir: &Path, name: &str) -> Result<()> {
        let file = piece_file(dir, name, NO_VOCALS);
        if !self.whole() || file.exists() {
            return Ok(());
        }
        // Under another name until it's finished, so half of one is never kept.
        let part = file.with_extension("saving");
        let samples = self.instrumental(original)?;
        audio::write_wav(&part, &audio::Audio { samples, channels: 2, rate: audio::RATE })?;
        fs::rename(&part, &file).with_context(|| format!("can't write {}", file.display()))
    }

    /// Put a song back together from the pieces saved in `dir`, or `None` if
    /// they aren't all there and unchanged.
    pub fn from_pieces(dir: &Path, name: &str) -> Result<Option<Song>> {
        let mut whole: Option<Song> = None;
        for stem in STEMS {
            let file = piece_file(dir, name, stem);
            // The note is written last, so half-saved pieces don't have one.
            let Some(piece) = file.is_file().then(|| Song::load_piece(&file)).transpose()?.flatten() else { return Ok(None) };
            if !piece.has(stem) {
                return Ok(None);
            }
            match &mut whole {
                None => whole = Some(piece),
                Some(song) => {
                    song.files.extend(piece.files);
                    song.levels.insert(stem, piece.levels[stem].clone());
                }
            }
        }
        Ok(whole.map(|song| Song { name: name.into(), ..song }))
    }

    pub fn has(&self, stem: &str) -> bool {
        self.files.contains_key(stem)
    }

    /// Whether this is a whole song, not a saved piece on its own.
    pub fn whole(&self) -> bool {
        STEMS.iter().all(|s| self.has(s))
    }

    /// Whether someone is singing during each beat.
    pub fn singing(&self) -> Vec<bool> {
        let floor = self.loudness("vocals") - 12.0;
        self.levels["vocals"].iter().map(|l| *l > floor).collect()
    }

    /// Overall loudness of a stem, in dB, ignoring silence.
    pub fn loudness(&self, stem: &str) -> f64 {
        let heard = self.levels[stem].iter().filter(|l| **l > -50.0);
        let (sum, n) = heard.fold((0.0, 0), |(s, n), l| (s + 10f64.powf(l / 10.0), n + 1));
        10.0 * (sum / n.max(1) as f64 + 1e-12).log10()
    }

    /// The whole song without its voice, otherwise as it was recorded.
    ///
    /// This takes the voice out of the original instead of adding up the other
    /// pieces, so only the mistakes made in splitting off the voice are heard.
    pub fn instrumental(&self, original: &Path) -> Result<Vec<f32>> {
        match self.original_without(original, &["vocals"])? {
            Some(mut out) => {
                limit(&mut out);
                Ok(out)
            }
            None => self.only(&["drums", "bass", "other"]),
        }
    }

    /// Everything but the voice and drums. Like [`Song::instrumental`], it's
    /// what's left of the original, so with the drums it makes the whole music.
    pub fn backing(&self, original: &Path) -> Result<Vec<f32>> {
        match self.original_without(original, &["vocals", "drums"])? {
            Some(out) => Ok(out),
            None => self.only(&["bass", "other"]),
        }
    }

    /// The original with these stems taken out, or `None` if they don't fit it.
    fn original_without(&self, original: &Path, stems: &[&str]) -> Result<Option<Vec<f32>>> {
        if !self.whole() {
            return Ok(None);
        }
        let mut out = audio::to_stereo(&audio::decode(original)?);
        for stem in stems {
            let samples = self.stem(stem)?;
            // They come from the same sound, so they line up; if not, don't guess.
            if out.len().abs_diff(samples.len()) > 8 {
                return Ok(None);
            }
            out.iter_mut().zip(samples).for_each(|(o, s)| *o -= s);
        }
        Ok(Some(out))
    }

    /// The whole song with only these stems, as far as it has them.
    pub fn only(&self, stems: &[&str]) -> Result<Vec<f32>> {
        let mut out: Vec<f32> = Vec::new();
        for stem in stems.iter().filter(|s| self.has(s)) {
            let samples = self.stem(stem)?;
            if out.is_empty() {
                out = samples;
            } else {
                out.iter_mut().zip(samples).for_each(|(o, s)| *o += s);
            }
        }
        limit(&mut out);
        Ok(out)
    }

    pub fn stem(&self, name: &str) -> Result<Vec<f32>> {
        let file = self.files.get(name).with_context(|| format!("{} has no {name}", self.name))?;
        audio::read_stem(file)
    }
}

/// Where [`Song::write_pieces`] puts a piece.
pub fn piece_file(dir: &Path, name: &str, stem: &str) -> PathBuf {
    dir.join(format!("{name} - {stem}.wav"))
}

/// Loudness during each beat, in dB.
fn beat_levels(beats: &Beats, samples: &[f32]) -> Vec<f64> {
    let index = |t: f64| ((t * audio::RATE as f64) as usize * 2).min(samples.len());
    let ends = beats.beats[1..].iter().copied().chain([beats.duration]);
    beats.beats.iter().zip(ends).map(|(a, b)| rms_db(&samples[index(*a)..index(b)])).collect()
}
