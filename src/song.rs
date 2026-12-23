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
use serde::Deserialize;

use crate::{audio, grid, key::Key, mix::{limit, rms_db}};

#[derive(Clone, Deserialize)]
pub struct Beats {
    pub duration: f64,
    /// Every beat, in seconds.
    pub beats: Vec<f64>,
    /// The first beat of every bar, in seconds.
    pub downbeats: Vec<f64>,
}

#[derive(Clone)]
pub struct Song {
    pub name: String,
    pub dir: PathBuf,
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
    pub fn load(path: &Path, root: &Path) -> Result<Song> {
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
        for stem in ["drums", "bass", "other", "vocals"] {
            let samples = audio::read_stem(&dir.join(format!("{stem}.wav")))?;
            let index = |t: f64| ((t * audio::RATE as f64) as usize * 2).min(samples.len());
            let ends = beats.beats[1..].iter().copied().chain([beats.duration]);
            let per_beat = beats.beats.iter().zip(ends);
            levels.insert(stem, per_beat.map(|(a, b)| rms_db(&samples[index(*a)..index(b)])).collect());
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
            dir,
            beats,
            levels,
        })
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
    pub fn instrumental(&self) -> Result<Vec<f32>> {
        let mut out = self.stem("drums")?;
        for part in ["bass", "other"] {
            out.iter_mut().zip(self.stem(part)?).for_each(|(o, s)| *o += s);
        }
        limit(&mut out);
        Ok(out)
    }

    pub fn stem(&self, name: &str) -> Result<Vec<f32>> {
        audio::read_stem(&self.dir.join(format!("{name}.wav")))
    }
}
