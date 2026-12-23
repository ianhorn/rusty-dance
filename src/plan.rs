//! Decides which part of which song plays when.

use anyhow::{Result, bail};

use crate::{grid, song::Song};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Drums,
    Bass,
    Other,
    Vocals,
}

impl Part {
    pub const ALL: [Part; 4] = [Part::Drums, Part::Bass, Part::Other, Part::Vocals];

    pub fn stem(self) -> &'static str {
        match self {
            Part::Drums => "drums",
            Part::Bass => "bass",
            Part::Other => "other",
            Part::Vocals => "vocals",
        }
    }
}

/// One part of one song, playing without a break.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub song: usize,
    pub part: Part,
    /// Index into the song's beats where this starts.
    pub from_beat: usize,
    /// Position in the mix.
    pub at_bar: usize,
    pub bars: usize,
    /// Louder or quieter than this part's usual level.
    pub gain_db: f64,
    /// Keep the song's own rises and falls, instead of levelling this clip.
    pub natural: bool,
    /// How long this fades in before it starts and out after it ends.
    /// Zero means a quick change right on the beat.
    pub overlap_beats: f64,
}

impl Clip {
    pub fn new(song: usize, part: Part, from_beat: usize, at_bar: usize, bars: usize) -> Clip {
        Clip { song, part, from_beat, at_bar, bars, gain_db: 0.0, natural: false, overlap_beats: 0.0 }
    }
}

const GROOVE: usize = 36;
const TUNE: usize = 32;

/// Alternate between songs. In each round one song supplies the groove and the
/// next supplies the tune, building up:
///
/// ```text
/// bars     4      8        16           8
/// drums    groove groove   groove       groove
/// bass                     tune         groove
/// other           tune     tune         tune
/// ```
///
/// For most of a round, bass and other come from the same song, so the chords
/// always agree with each other. With `vocals`, the tune's singer comes along.
pub fn automatic(songs: &[Song], rounds: usize, bpm: f64, vocals: bool) -> Result<Vec<Clip>> {
    let mut clips = Vec::new();
    let unused = || songs.iter().map(|s| vec![false; s.beats.beats.len()]).collect::<Vec<_>>();
    // Nobody minds hearing the same drums again, but repeated verses stand out.
    let (mut used_grooves, mut used_tunes) = (unused(), unused());
    let taste = Taste { repeats: 80.0, vocals: if vocals { 0.15 } else { -0.15 } };
    let mut tunes: Vec<Vec<usize>> = vec![Vec::new(); songs.len()];
    for round in 0..rounds {
        let tune = (round + 1) % songs.len();
        let need = TUNE * grid::beats_per_bar(songs[tune].bpm, bpm);
        let used = &mut used_tunes[tune];
        tunes[tune].push(best_run(&songs[tune], need, &[Part::Other, Part::Bass], used, &taste)?);
    }
    // Play each song's verses in their original order.
    tunes.iter_mut().for_each(|t| t.sort_by(|a, b| b.cmp(a)));
    for round in 0..rounds {
        let (groove, tune) = (round % songs.len(), (round + 1) % songs.len());
        let at = round * GROOVE;
        let (gb, tb) = (
            grid::beats_per_bar(songs[groove].bpm, bpm),
            grid::beats_per_bar(songs[tune].bpm, bpm),
        );
        let used = &mut used_grooves[groove];
        let parts = [Part::Drums, Part::Bass];
        let g = best_run(&songs[groove], GROOVE * gb, &parts, used, &Taste::default())?;
        let t = tunes[tune].pop().expect("one was picked for each round");
        let mut add = |song, part, from_beat, offset, bars| {
            clips.push(Clip::new(song, part, from_beat, at + offset, bars))
        };
        add(groove, Part::Drums, g, 0, 36);
        add(tune, Part::Other, t, 4, 32);
        if vocals {
            add(tune, Part::Vocals, t, 4, 32);
        }
        add(tune, Part::Bass, t + 8 * tb, 12, 16);
        add(groove, Part::Bass, g + 28 * gb, 28, 8);
    }
    Ok(clips)
}

/// What to look for in a stretch of a song.
pub(crate) struct Taste {
    /// Points lost for replaying something already used.
    pub repeats: f64,
    /// Points per dB of singing. Negative for instrumentals, because vocal
    /// removal is never perfect.
    pub vocals: f64,
}

impl Default for Taste {
    fn default() -> Taste {
        Taste { repeats: 20.0, vocals: -0.15 }
    }
}

/// Find the best stretch of a song: steady bars, the wanted parts clearly
/// audible throughout, and to the given taste.
pub(crate) fn best_run(
    song: &Song,
    need: usize,
    parts: &[Part],
    used: &mut [bool],
    taste: &Taste,
) -> Result<usize> {
    let beats = &song.beats.beats;
    let starts = grid::bar_starts(beats, &song.beats.downbeats);
    let mut best: Option<(f64, usize)> = None;
    for from in 0..beats.len().saturating_sub(need) {
        if !starts[from] {
            continue;
        }
        let run = from..from + need;
        let level = |stem: &str| -> Vec<f64> {
            song.levels[stem][run.clone()].chunks(4).map(|b| b.iter().sum::<f64>() / 4.0).collect()
        };
        let mut score = 40.0 * grid::regularity(&beats[from..=from + need], &starts[run.clone()]);
        for part in parts {
            let mut bars = level(part.stem());
            bars.sort_by(f64::total_cmp);
            // A quiet-ish bar matters more than the average: no holes, please.
            score += bars[bars.len() / 8] / parts.len() as f64;
        }
        let vocals = level("vocals");
        score += taste.vocals * vocals.iter().sum::<f64>() / vocals.len() as f64;
        score -= taste.repeats * used[run].iter().filter(|u| **u).count() as f64 / need as f64;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, from));
        }
    }
    let Some((_, from)) = best else {
        bail!("{} is too short: it needs at least {need} beats at this tempo", song.name);
    };
    used[from..from + need].fill(true);
    Ok(from)
}
