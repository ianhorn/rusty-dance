use std::{
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use rusty_mixer::{
    audio::{self, Audio, RATE},
    make::{self, Made, clock},
    mix::{self, Ending, Settings},
    piece::{self, Wanted, parse_time},
    routine,
    song::Song,
};

/// Turn songs you like into instrumental mixes and gymnastics floor music.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Remove the voice from songs and save each as its own file
    Instrumental {
        #[arg(required = true)]
        songs: Vec<PathBuf>,
        /// Folder to save them in
        #[arg(short, long, default_value = "out/instrumentals")]
        folder: PathBuf,
        /// Save as .wav (bigger, no quality loss) instead of .mp3
        #[arg(long)]
        wav: bool,
    },
    /// Save the drums, bass, other and vocals of songs as separate files, and
    /// a copy without the voice
    Pieces {
        #[arg(required = true)]
        songs: Vec<PathBuf>,
        /// Folder to save them in; each song gets its own inside it
        #[arg(short, long, default_value = "pieces")]
        folder: PathBuf,
    },
    /// Join parts of songs that you choose, one after another or layered
    Piece {
        /// Parts in playing order, like "song.mp3@0:30-1:15". Put + in front to
        /// play one at the same time as the part before it
        #[arg(required = true, value_parser = piece::parse_request)]
        parts: Vec<piece::Request>,
        /// Where to save it (.mp3 or .wav)
        #[arg(short, long, default_value = "out/piece.mp3")]
        output: PathBuf,
        #[command(flatten)]
        sound: Sound,
    },
    /// Make floor music for a gymnastics routine, with a cue sheet
    Routine {
        /// One to three songs: opening, contrast, finale
        #[arg(required = true, num_args = 1..=3)]
        songs: Vec<PathBuf>,
        /// USA Gymnastics Development Program level; sets the time limit
        #[arg(long, value_parser = clap::value_parser!(u8).range(6..=10))]
        level: u8,
        /// Length, like 1:15 [default: 2 seconds under the level's limit]
        #[arg(long, value_parser = parse_time)]
        length: Option<f64>,
        /// Times to accent, like 0:12,0:47; each moves to the nearest beat
        #[arg(long, value_delimiter = ',', value_parser = parse_time)]
        accent: Vec<f64>,
        /// Where to save it (.mp3 or .wav)
        #[arg(short, long, default_value = "out/routine.mp3")]
        output: PathBuf,
        #[command(flatten)]
        sound: Sound,
    },
    /// Weave two whole songs into one, for listening
    Blend {
        #[arg(required = true, num_args = 2)]
        songs: Vec<PathBuf>,
        /// Where to save it (.mp3 or .wav)
        #[arg(short, long, default_value = "out/blend.mp3")]
        output: PathBuf,
        /// Keep the singing
        #[arg(long)]
        vocals: bool,
        #[command(flatten)]
        sound: Sound,
    },
    /// Layer songs: the drums of one under the tune of another, then swap
    #[command(alias = "mix")]
    Mashup {
        #[arg(required = true, num_args = 2..)]
        songs: Vec<PathBuf>,
        /// Where to save it (.mp3 or .wav)
        #[arg(short, long, default_value = "out/mashup.mp3")]
        output: PathBuf,
        /// How many rounds to play, each about 36 bars [default: one per song]
        #[arg(long)]
        rounds: Option<usize>,
        /// Keep the singing
        #[arg(long)]
        vocals: bool,
        #[command(flatten)]
        sound: Sound,
    },
}

#[derive(Args)]
struct Sound {
    /// Tempo [default: the fastest song's]
    #[arg(long)]
    bpm: Option<f64>,
    /// Leave every song at its original pitch
    #[arg(long)]
    no_key_match: bool,
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Loads the songs, checking the options first, as loading can be slow.
fn load(paths: &[PathBuf], sound: &Sound) -> Result<(Vec<Song>, make::Sound)> {
    if sound.bpm.is_some_and(|b| !(40.0..=220.0).contains(&b)) {
        bail!("--bpm should be between 40 and 220");
    }
    let songs = paths.iter().map(|p| Song::load(p, root())).collect::<Result<Vec<_>>>()?;
    Ok((songs, make::Sound { bpm: sound.bpm, key_match: !sound.no_key_match }))
}

/// Prints what plays when, and saves the mix.
fn show(made: Made, output: &Path) -> Result<()> {
    for line in &made.lines {
        println!("{line}");
    }
    save(output, made.samples)
}

fn save(path: &Path, samples: Vec<f32>) -> Result<()> {
    let length = samples.len() as f64 / 2.0 / RATE as f64;
    audio::save(path, &Audio { samples, channels: 2, rate: RATE })?;
    println!("Saved {} ({})", path.display(), clock(length));
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Instrumental { songs, folder, wav } => {
            for path in &songs {
                let song = Song::load(path, root())?;
                let name = format!("{} (instrumental).{}", song.name, if wav { "wav" } else { "mp3" });
                save(&folder.join(name), song.instrumental(path)?)?;
            }
            Ok(())
        }
        Command::Pieces { songs, folder } => {
            for path in &songs {
                let song = Song::load(path, root())?;
                println!("Saved {}", song.save_pieces(path, &folder, &song.name)?.display());
            }
            Ok(())
        }
        Command::Piece { parts, output, sound } => {
            let mut paths: Vec<PathBuf> = Vec::new();
            for p in &parts {
                if !paths.contains(&p.path) {
                    paths.push(p.path.clone());
                }
            }
            let (songs, sound) = load(&paths, &sound)?;
            let index = |p: &PathBuf| paths.iter().position(|q| q == p).unwrap_or(0);
            let wanted: Vec<_> = parts.iter().map(|p| Wanted {
                song: index(&p.path),
                from: p.from,
                to: p.to,
                parts: piece::MUSIC.to_vec(),
                together: p.together,
            }).collect();
            show(make::piece(&songs, &wanted, &sound)?, &output)
        }
        Command::Mashup { songs, output, rounds, vocals, sound } => {
            let (songs, sound) = load(&songs, &sound)?;
            let rounds = rounds.unwrap_or(songs.len());
            show(make::mashup(&songs, rounds, vocals, &sound)?, &output)
        }
        Command::Blend { songs, output, vocals, sound } => {
            let (songs, sound) = load(&songs, &sound)?;
            let songs: [Song; 2] = songs.try_into().ok().context("blend needs two songs")?;
            show(make::blend(songs, vocals, &sound)?, &output)
        }
        Command::Routine { songs, level, length, accent, output, sound } => {
            let limit = routine::time_limit(level);
            let length = length.unwrap_or(limit - 2.0);
            if length > limit {
                bail!("level {level} routines can't be longer than {}", clock(limit));
            }
            let (songs, sound) = load(&songs, &sound)?;
            make::need_whole(&songs)?;
            let (bpm, shifts) = make::tempo(&songs, &sound)?;
            let r = routine::plan(&songs, length, bpm)?;
            for line in make::describe(&songs, r.bpm, &shifts) {
                println!("{line}");
            }

            let beat = 60.0 / r.bpm;
            let mut accents = Vec::new();
            for t in accent {
                let nearest = (t / beat).round() as usize;
                if nearest == 0 || nearest >= r.bars * 4 {
                    bail!("the accent at {} is outside the music", clock(t));
                }
                accents.push(nearest);
            }
            let sheet = cue_sheet(&r, &songs, level, limit, &accents)?;
            println!("\n{sheet}");
            let cues = output.with_extension("txt");
            // A breath before the finale and the last hit makes both land.
            accents.push(r.sections[4].at_bar * 4);
            accents.push(r.bars * 4);
            accents.sort();
            accents.dedup();
            let ending = Ending::Hit { bar: r.bars, ring: routine::RING };
            let settings = Settings { bpm: r.bpm, shifts, ending, accents };
            save(&output, mix::render(&songs, &r.clips, &settings)?)?;
            fs::write(&cues, sheet).with_context(|| format!("can't write {}", cues.display()))?;
            println!("Saved {}", cues.display());
            Ok(())
        }
    }
}

fn cue_sheet(
    r: &routine::Routine,
    songs: &[Song],
    level: u8,
    limit: f64,
    accents: &[usize],
) -> Result<String> {
    let bar = 240.0 / r.bpm;
    let mut out = String::new();
    writeln!(out, "Level {level} floor music, {:.1} BPM. Time limit {}.", r.bpm, clock(limit))?;
    writeln!(out, "\n  time    8-counts")?;
    for s in &r.sections {
        writeln!(
            out,
            "  {}  {:>4}     {:10} {} [{}]",
            clock(s.at_bar as f64 * bar),
            s.bars / 2,
            s.name,
            s.idea,
            songs[s.song].name
        )?;
    }
    writeln!(out, "  {}           FINAL HIT  hold the last pose", clock(r.bars as f64 * bar))?;
    for a in accents {
        writeln!(out, "  {}           accent", clock(*a as f64 * bar / 4.0))?;
    }
    writeln!(
        out,
        "\nThe clock runs from the first movement after the music starts to the final\n\
         held pose. Have the coach confirm the limit and the music for your season."
    )?;
    Ok(out)
}
