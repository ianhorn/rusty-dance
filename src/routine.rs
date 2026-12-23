//! Gymnastics floor music: a short track with an opening, contrast, a big
//! finish, and a definite last hit.

use anyhow::{Result, bail};

use crate::{
    grid,
    plan::{Clip, Part, Taste, best_run},
    song::Song,
};

/// How long the last hit rings, in seconds.
pub const RING: f64 = 1.5;

/// Longest routine allowed, in seconds, for USA Gymnastics Development
/// Program levels 6-10. From the official event rules chart
/// (static.usagym.org/PDFs/Women/Rules/dpcop/eventrulescharts6_10.pdf), read
/// December 2026. Check it again each season.
pub fn time_limit(level: u8) -> f64 {
    if level <= 7 { 80.0 } else { 90.0 }
}

pub struct Section {
    pub name: &'static str,
    pub idea: &'static str,
    pub at_bar: usize,
    pub bars: usize,
    pub song: usize,
}

pub struct Routine {
    /// Nudged from the requested tempo so whole bars fill the length exactly.
    pub bpm: f64,
    pub bars: usize,
    pub sections: Vec<Section>,
    pub clips: Vec<Clip>,
}

/// Whole 8-counts (pairs of bars) that best fill `length` seconds including the final ring, and
/// the tempo that makes them fit exactly.
fn fit(length: f64, bpm: f64) -> (usize, f64) {
    let music = length - RING;
    let bars = (music * bpm / 480.0).round().max(1.0) * 2.0;
    (bars as usize, bars * 240.0 / music)
}

/// Bars in each section: opening, first pass, middle, build, finale.
fn split(bars: usize) -> [usize; 5] {
    let (open, build) = if bars >= 26 { (4, 4) } else { (2, 2) };
    let rest = bars - open - build;
    let even = |share: f64| (rest as f64 * share / 2.0).round() as usize * 2;
    let (first, middle) = (even(0.36), even(0.27));
    [open, first, middle, build, rest - first - middle]
}

pub fn plan(songs: &[Song], length: f64, bpm: f64) -> Result<Routine> {
    let (bars, bpm) = fit(length, bpm);
    if bars < 14 {
        bail!("only {bars} bars fit; try a longer length or a faster --bpm");
    }
    let [open, first, middle, build, finale] = split(bars);
    let n = songs.len();
    // Song A opens, B contrasts, and the finale is C, or A again.
    let (a, b, c) = (0, 1 % n, 2 % n);
    let loudness = |s: &Song| grid::median(s.levels["drums"].clone());
    let groove = (0..n).max_by(|x, y| loudness(&songs[*x]).total_cmp(&loudness(&songs[*y]))).unwrap();

    let mut used: Vec<Vec<bool>> = songs.iter().map(|s| vec![false; s.beats.beats.len()]).collect();
    let mut find = |song: usize, bars: usize, parts: &[Part]| {
        let per_bar = grid::beats_per_bar(songs[song].bpm, bpm);
        best_run(&songs[song], bars * per_bar, parts, &mut used[song], &Taste::default())
    };
    let mut clips = Vec::new();
    let mut add = |song: usize, part, from: usize, skip: usize, at_bar, bars, gain_db| {
        let from_beat = from + skip * grid::beats_per_bar(songs[song].bpm, bpm);
        clips.push(Clip { gain_db, ..Clip::new(song, part, from_beat, at_bar, bars) });
    };
    let tune = [Part::Other, Part::Bass];

    // Each tune plays unbroken across its sections, bass and chords together.
    let from = find(a, open + first, &tune)?;
    add(a, Part::Other, from, 0, 0, open, 2.0);
    add(a, Part::Other, from, open, open, first, 0.0);
    add(a, Part::Bass, from, open, open, first, 0.0);

    let at = open + first;
    let from = find(b, middle + build, &tune)?;
    add(b, Part::Other, from, 0, at, middle, -1.0);
    add(b, Part::Bass, from, middle / 2, at + middle / 2, middle - middle / 2, -4.0);
    add(b, Part::Other, from, middle, at + middle, build, 0.0);
    add(b, Part::Bass, from, middle, at + middle, build, 0.0);

    // The finale runs one bar over, so the last hit has something to ring.
    let last = at + middle + build;
    let from = find(c, finale + 1, &tune)?;
    add(c, Part::Other, from, 0, last, finale + 1, 1.5);
    add(c, Part::Bass, from, 0, last, finale + 1, 1.0);

    let from = find(groove, first, &[Part::Drums])?;
    add(groove, Part::Drums, from, 0, open, first, 0.0);
    let from = find(groove, build + finale + 1, &[Part::Drums])?;
    add(groove, Part::Drums, from, 0, at + middle, build, -2.0);
    add(groove, Part::Drums, from, build, last, finale + 1, 1.0);

    let mut at_bar = 0;
    let sections = [
        ("Opening", "tune alone: opening pose, first movement", open, a),
        ("First pass", "drums and bass come in: power", first, a),
        ("Middle", "no drums, softer: leaps, turns, dance", middle, b),
        ("Build", "drums return: energy rising", build, b),
        ("Finale", "everything at full: last pass", finale, c),
    ]
    .map(|(name, idea, bars, song)| {
        at_bar += bars;
        Section { name, idea, at_bar: at_bar - bars, bars, song }
    })
    .into();
    Ok(Routine { bpm, bars, sections, clips })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_bars_fill_the_length() {
        for length in [60.0, 78.0, 88.0] {
            for bpm in [66.0, 92.0, 120.0, 140.0] {
                let (bars, fitted) = fit(length, bpm);
                assert!((bars as f64 * 240.0 / fitted + RING - length).abs() < 1e-9);
                assert!((fitted / bpm - 1.0).abs() < 0.06, "{bpm} became {fitted}");
                let parts = split(bars);
                assert_eq!(parts.iter().sum::<usize>(), bars);
                assert!(parts.iter().all(|p| *p >= 2 && p % 2 == 0), "{parts:?}");
            }
        }
    }

    #[test]
    fn official_limits() {
        assert_eq!([6, 7, 8, 9, 10].map(time_limit), [80.0, 80.0, 90.0, 90.0, 90.0]);
    }
}
