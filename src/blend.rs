//! Two songs woven into one for listening. Both play in order from start to
//! finish: sometimes alone, sometimes trading drums, sometimes together.

use anyhow::{Result, bail};

use crate::{
    grid, key,
    plan::{Clip, Part},
    song::Song,
};

/// Bars per phrase. Changes only happen between phrases.
const PHRASE: usize = 8;
/// How well chords must agree (-1..=1) for both tunes to play at once.
const AGREE: f64 = 0.35;
/// Above this, playing both tunes beats swapping drums.
const STRONGLY_AGREE: f64 = 0.55;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Texture {
    /// One song by itself.
    Solo(usize),
    /// This song's drums under the other song's bass and tune.
    DrumsOf(usize),
    /// Both tunes, over the first song's drums and bass.
    Together,
}

pub struct Phrase {
    pub at_bar: usize,
    pub bars: usize,
    pub texture: Texture,
    /// Where each song is, as a beat index, if it plays.
    pub from: [Option<usize>; 2],
    /// Which songs' singers are heard.
    pub sings: [bool; 2],
}

pub struct Blend {
    pub phrases: Vec<Phrase>,
    pub clips: Vec<Clip>,
    pub bars: usize,
}

/// The longest run of unbroken 4-beat bars: first beat index and bar count.
fn steady_run(song: &Song, per_bar: usize) -> (usize, usize) {
    let beats = &song.beats.beats;
    let starts = grid::bar_starts(beats, &song.beats.downbeats);
    let at: Vec<usize> = (0..beats.len()).filter(|i| starts[*i]).collect();
    let (mut best, mut from) = ((0, 0), 0);
    for i in 1..=at.len() {
        if i == at.len() || at[i] - at[i - 1] != 4 {
            if at[i - 1] - at[from] > best.1 {
                best = (at[from], at[i - 1] - at[from]);
            }
            from = i;
        }
    }
    let (mut first, mut count) = best;
    // Bar lines are easily misheard in an intro, but if the beat itself is
    // steady, count bars backwards into it.
    let period = 60.0 / song.bpm;
    let steady = |i: usize| ((beats[i + 1] - beats[i]) / period - 1.0).abs() < 0.12;
    while first >= 4 && (first - 4..first).all(steady) {
        first -= 4;
        count += 4;
    }
    (first, count / per_bar)
}

/// The order of events, for `a` phrases of the longer song (0) and `b` of the
/// shorter (1). Every phrase of both songs is used exactly once.
fn arrange(a: usize, b: usize) -> Vec<Texture> {
    use Texture::*;
    let cycle = [DrumsOf(0), Solo(1), DrumsOf(1), Together];
    let guests: Vec<Texture> = cycle.iter().copied().cycle().take(b).collect();
    let shared = guests.iter().filter(|t| **t != Solo(1)).count();
    let alone = a.saturating_sub(shared);
    // The guest visits two phrases at a time, with solos spread between.
    let visits: Vec<&[Texture]> = guests.chunks(2).collect();
    let slots = visits.len() + 1;
    let mut out = Vec::new();
    for slot in 0..slots {
        let solos = alone / slots + usize::from(slot < alone % slots);
        out.extend(std::iter::repeat_n(Solo(0), solos));
        if let Some(visit) = visits.get(slot) {
            out.extend_from_slice(visit);
        }
    }
    out
}

/// `songs[0]` must be the longer one.
pub fn plan(songs: &[Song; 2], bpm: f64, shifts: &[f64], vocals: bool) -> Result<Blend> {
    let per_bar = [0, 1].map(|i| grid::beats_per_bar(songs[i].bpm, bpm));
    let runs = [0, 1].map(|i| steady_run(&songs[i], per_bar[i]));
    let whole = runs.map(|(_, bars)| bars / PHRASE);
    if whole[1] < 2 || whole[0] < whole[1] {
        bail!("couldn't find enough steady bars to blend these songs");
    }

    let mut harmony = Vec::new();
    for song in songs {
        let mut notes = song.stem("other")?;
        notes.iter_mut().zip(song.stem("bass")?).for_each(|(o, b)| *o += b);
        harmony.push(notes);
    }
    // Average agreement between the songs' notes, bar by bar.
    let agreement = |from: [usize; 2]| {
        let total: f64 = (0..PHRASE)
            .map(|bar| {
                let [x, y] = [0, 1].map(|i| {
                    let at = |b: usize| {
                        let t = songs[i].grid[b.min(songs[i].grid.len() - 1)];
                        ((t * crate::audio::RATE as f64) as usize * 2).min(harmony[i].len())
                    };
                    let start = from[i] + bar * per_bar[i];
                    key::chroma(&harmony[i][at(start)..at(start + per_bar[i])], shifts[i])
                });
                key::similarity(&x, &y)
            })
            .sum();
        total / PHRASE as f64
    };

    let singing = [0, 1].map(|i| songs[i].singing());
    // Sung beats so far in the parts played, and how many were heard.
    let (mut offered, mut heard) = ([0.0f64; 2], [0.0f64; 2]);
    let mut heads = runs.map(|(first, _)| first);
    let mut phrases: Vec<Phrase> = Vec::new();
    let mut at_bar = 0;
    let order = arrange(whole[0], whole[1]);
    for (n, mut texture) in order.iter().copied().enumerate() {
        let plays = match texture {
            Texture::Solo(s) => [s == 0, s == 1],
            _ => [true, true],
        };
        // Play both tunes at once wherever their chords agree, and only there.
        if plays == [true, true] {
            let score = agreement(heads);
            if score >= STRONGLY_AGREE {
                texture = Texture::Together;
            } else if texture == Texture::Together && score < AGREE {
                texture = Texture::DrumsOf(0);
            }
        }
        // The longer song's last few bars don't fill a phrase; keep them.
        let last = n + 1 == order.len();
        let extra = if last && texture == Texture::Solo(0) { runs[0].1 % PHRASE } else { 0 };
        let bars = PHRASE + extra;
        let from = [0, 1].map(|i| plays[i].then_some(heads[i]));
        // Which mix beats of this phrase each song sings on, if it plays.
        let voice = [0, 1].map(|i| -> Vec<bool> {
            let at = |b: usize| (heads[i] + b * per_bar[i] / 4).min(singing[i].len() - 1);
            (0..bars * 4).map(|b| plays[i] && singing[i][at(b)]).collect()
        });
        let count = |i: usize| voice[i].iter().filter(|s| **s).count() as f64;
        let mut sings = match texture {
            Texture::Solo(s) => [s == 0, s == 1],
            Texture::DrumsOf(s) => [s == 1, s == 0],
            Texture::Together => {
                // Two singers at once is a muddle. Unless they mostly take
                // turns anyway, it goes to whoever has had less of a chance.
                let clash = voice[0].iter().zip(&voice[1]).filter(|(x, y)| **x && **y).count();
                if clash <= 2 {
                    [true, true]
                } else {
                    let share = |i: usize| heard[i] / offered[i].max(1.0);
                    let first = share(0) < share(1);
                    [first, !first]
                }
            }
        };
        for i in 0..2 {
            offered[i] += count(i);
            heard[i] += if sings[i] { count(i) } else { 0.0 };
        }
        if !vocals {
            sings = [false, false];
        }
        for i in 0..2 {
            heads[i] += if plays[i] { bars * per_bar[i] } else { 0 };
        }
        phrases.push(Phrase { at_bar, bars, texture, from, sings });
        at_bar += bars;
    }

    let mut clips: Vec<Clip> = Vec::new();
    for p in &phrases {
        use Texture::*;
        let parts: &[(usize, Part, f64)] = match p.texture {
            Solo(s) => &[(s, Part::Drums, 0.0), (s, Part::Bass, 0.0), (s, Part::Other, 1.0)],
            DrumsOf(s) => {
                &[(s, Part::Drums, 0.0), (1 - s, Part::Bass, 0.0), (1 - s, Part::Other, 1.0)]
            }
            Together => &[
                (0, Part::Drums, 0.0),
                (0, Part::Bass, 0.0),
                (0, Part::Other, -1.0),
                (1, Part::Other, -1.0),
            ],
        };
        let voices = (0..2).filter(|i| p.sings[*i]).map(|i| (i, Part::Vocals, 0.0));
        for (song, part, gain_db) in parts.iter().copied().chain(voices) {
            let from_beat = p.from[song].expect("song is playing");
            // Carry on without a seam if this part was already playing.
            let going = clips.iter_mut().find(|c| {
                c.song == song
                    && c.part == part
                    && c.gain_db == gain_db
                    && c.at_bar + c.bars == p.at_bar
                    && c.from_beat + c.bars * per_bar[song] == from_beat
            });
            match going {
                Some(clip) => clip.bars += p.bars,
                None => {
                    let mut clip = Clip::new(song, part, from_beat, p.at_bar, p.bars);
                    clip.gain_db = gain_db;
                    clip.natural = true;
                    // Tunes melt into each other; drums and bass change on the beat.
                    clip.overlap_beats = match part {
                        Part::Other | Part::Vocals => 2.0,
                        Part::Drums | Part::Bass => 0.0,
                    };
                    clips.push(clip);
                }
            }
        }
    }
    Ok(Blend { phrases, clips, bars: at_bar })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_phrase_is_used_once() {
        for a in 2..30 {
            for b in 2..=a {
                let order = arrange(a, b);
                let count = |s: usize| order.iter().filter(|t| **t != Texture::Solo(1 - s)).count();
                assert_eq!(count(1), b);
                assert_eq!(count(0), a, "a={a} b={b}");
            }
        }
    }
}
