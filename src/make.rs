//! The three mixes, made from songs already loaded: what the command line and
//! the window both call. Each returns the mixed samples (stereo, at
//! [`RATE`](crate::audio::RATE)) and lines that say what plays when.

use anyhow::{Context, Result, bail};

use crate::{
    blend::{self, Texture},
    grid,
    mix::{self, Ending, Settings},
    piece::{self, Wanted},
    plan,
    song::Song,
};

/// Tempo and pitch, shared by every mix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    /// Beats per minute; `None` takes the fastest song's.
    pub bpm: Option<f64>,
    /// Shift every song to the first one's key.
    pub key_match: bool,
}

impl Default for Sound {
    fn default() -> Self {
        Sound { bpm: None, key_match: true }
    }
}

pub struct Made {
    /// Interleaved stereo.
    pub samples: Vec<f32>,
    /// What plays when, a line each, for showing.
    pub lines: Vec<String>,
}

impl Made {
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / 2.0 / crate::audio::RATE as f64
    }
}

/// "1:05.3" for 65.3 seconds.
pub fn clock(t: f64) -> String {
    let tenths = (t.max(0.0) * 10.0).round() as u32;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// The mix's tempo, and how far to shift each song's pitch.
pub fn tempo(songs: &[Song], sound: &Sound) -> Result<(f64, Vec<f64>)> {
    if songs.is_empty() {
        bail!("no songs to mix");
    }
    if sound.bpm.is_some_and(|b| !(40.0..=220.0).contains(&b)) {
        bail!("the tempo should be between 40 and 220 BPM");
    }
    let fastest = songs.iter().map(|s| s.bpm).fold(0.0, f64::max).round();
    let shift = |s: &Song| if sound.key_match { s.key.shift_to(&songs[0].key) } else { 0.0 };
    Ok((sound.bpm.unwrap_or(fastest), songs.iter().map(shift).collect()))
}

/// The tempo, and how each song is changed to fit it.
pub fn describe(songs: &[Song], bpm: f64, shifts: &[f64]) -> Vec<String> {
    let mut lines = vec![format!("Tempo: {bpm:.1} BPM")];
    for (s, shift) in songs.iter().zip(shifts) {
        let speed = grid::speed(s.bpm, bpm);
        lines.push(format!(
            "  {}: {:.1} BPM, {} -> speed x{speed:.2}, pitch {shift:+.2} semitones",
            s.name, s.bpm, s.key
        ));
    }
    lines
}

/// Mixes that choose what plays by themselves need every part of a song.
pub fn need_whole(songs: &[Song]) -> Result<()> {
    if let Some(s) = songs.iter().find(|s| !s.whole()) {
        bail!("{} is a single piece; this mix needs whole songs. Use it in a piecemeal mix", s.name);
    }
    Ok(())
}

fn settings(bpm: f64, shifts: Vec<f64>) -> Settings {
    Settings { bpm, shifts, ending: Ending::Fade, accents: vec![] }
}

/// Chosen stretches of songs, one after another or together, in playing order.
pub fn piece(songs: &[Song], wanted: &[Wanted], sound: &Sound) -> Result<Made> {
    if wanted.is_empty() {
        bail!("add a part to play");
    }
    if wanted.iter().any(|w| w.song >= songs.len()) {
        bail!("a part names a song that isn't loaded");
    }
    let (bpm, shifts) = tempo(songs, sound)?;
    let mut lines = describe(songs, bpm, &shifts);
    let (pieces, clips) = piece::plan(songs, wanted, bpm)?;
    for p in &pieces {
        lines.push(format!(
            "  {} {}{} from {} to {} ({} bars)",
            clock(p.at_bar as f64 * 240.0 / bpm),
            songs[p.song].name,
            if p.parts.len() == piece::MUSIC.len() || !songs[p.song].whole() {
                String::new()
            } else {
                format!(" [{}]", p.parts.iter().map(|p| p.stem()).collect::<Vec<_>>().join(", "))
            },
            clock(p.from),
            clock(p.to),
            p.bars
        ));
    }
    let samples = mix::render(songs, &clips, &settings(bpm, shifts))?;
    Ok(Made { samples, lines })
}

/// The drums of one song under the tune of another, then swapped.
pub fn mashup(songs: &[Song], rounds: usize, vocals: bool, sound: &Sound) -> Result<Made> {
    if songs.len() < 2 {
        bail!("a mashup needs two songs or more");
    }
    need_whole(songs)?;
    let (bpm, shifts) = tempo(songs, sound)?;
    let mut lines = describe(songs, bpm, &shifts);
    let clips = plan::automatic(songs, rounds.max(1), bpm, vocals)?;
    for c in &clips {
        lines.push(format!(
            "  {} {:6} {:2} bars of {} (from {})",
            clock(c.at_bar as f64 * 240.0 / bpm),
            c.part.stem(),
            c.bars,
            songs[c.song].name,
            clock(songs[c.song].grid[c.from_beat]),
        ));
    }
    let samples = mix::render(songs, &clips, &settings(bpm, shifts))?;
    Ok(Made { samples, lines })
}

/// Two whole songs woven together, the longer one first.
pub fn blend(songs: [Song; 2], vocals: bool, sound: &Sound) -> Result<Made> {
    need_whole(&songs)?;
    let (bpm, shifts) = tempo(&songs, sound)?;
    let mut lines = describe(&songs, bpm, &shifts);
    let mut both: Vec<(Song, f64)> = songs.into_iter().zip(shifts).collect();
    both.sort_by(|a, b| b.0.beats.duration.total_cmp(&a.0.beats.duration));
    let (songs, shifts): (Vec<Song>, Vec<f64>) = both.into_iter().unzip();
    let songs: [Song; 2] = songs.try_into().ok().context("a blend needs two songs")?;
    let b = blend::plan(&songs, bpm, &shifts, vocals)?;
    let names = songs.each_ref().map(|s| s.name.as_str());
    for p in &b.phrases {
        let what = match p.texture {
            Texture::Solo(s) => names[s].to_string(),
            Texture::DrumsOf(s) => format!("{} over {}'s drums", names[1 - s], names[s]),
            Texture::Together => "both together".to_string(),
        };
        let singer = match p.sings {
            [true, true] => ", both singing".to_string(),
            [false, false] => String::new(),
            [first, _] => format!(", singing: {}", names[usize::from(!first)]),
        };
        lines.push(format!("  {} {what}{singer}", clock(p.at_bar as f64 * 240.0 / bpm)));
    }
    let samples = mix::render(&songs, &b.clips, &settings(bpm, shifts))?;
    Ok(Made { samples, lines })
}
