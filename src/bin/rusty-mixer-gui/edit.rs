//! What a project holds, and the rules for editing it. Nothing moves unless it
//! is moved: a clip dropped on another covers it, as in a video editor.

use std::path::PathBuf;

use rusty_mixer::{grid, key::Key};
use serde::{Deserialize, Serialize};

/// Which of [`Part::ALL`](rusty_mixer::plan::Part::ALL) play.
pub type Stems = [bool; 4];
/// Everything but the voice.
pub const MUSIC: Stems = [true, true, true, false];

/// Everything that can be undone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Edit {
    /// Beats per minute, once there's a clip or it's been set.
    pub tempo: Option<f64>,
    /// What songs are shifted to, if they are.
    pub key: Option<Key>,
    pub match_keys: bool,
    pub media: Vec<Media>,
    pub tracks: Vec<Track>,
    pub clips: Vec<Clip>,
}

/// A song in the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub id: u64,
    pub name: String,
    /// The project's own copy, relative to the project's folder.
    pub file: PathBuf,
    /// Where it was imported from.
    pub origin: PathBuf,
    /// Which colour it has.
    pub color: usize,
    /// Its tempo, once it's been analysed.
    pub bpm: Option<f64>,
    /// The stretch marked to use, in seconds.
    pub mark: Option<(f64, f64)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    pub mute: bool,
    pub solo: bool,
    /// In dB.
    pub volume: f32,
}

impl Track {
    pub fn new(name: impl Into<String>) -> Track {
        Track { name: name.into(), mute: false, solo: false, volume: 0.0 }
    }
}

/// A stretch of a song on a track. Times in the mix are in its beats.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    pub media: u64,
    /// The stretch: its first beat in the song, and how many.
    pub first: usize,
    pub beats: usize,
    pub stems: Stems,
    pub at: usize,
    pub track: usize,
    /// In dB.
    pub volume: f32,
    /// In beats of the mix.
    pub fade_in: f32,
    pub fade_out: f32,
}

/// How a song's beats line up with the mix's: this many of its beats take this
/// many of the mix's. One or the other is 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub song: usize,
    pub mix: usize,
}

impl Step {
    pub fn of(song_bpm: f64, tempo: f64) -> Step {
        let per_bar = grid::beats_per_bar(song_bpm, tempo);
        if per_bar >= 4 { Step { song: per_bar / 4, mix: 1 } } else { Step { song: 1, mix: 4 / per_bar } }
    }
}

impl Clip {
    /// In beats of the mix.
    pub fn len(&self, step: Step) -> usize {
        (self.beats / step.song).max(1) * step.mix
    }

    pub fn end(&self, step: Step) -> usize {
        self.at + self.len(step)
    }

    /// Shortens it to at most `len`, or `None` if nothing's left.
    fn keep_start(&self, len: usize, step: Step) -> Option<Clip> {
        let steps = len.min(self.len(step)) / step.mix;
        (steps > 0).then(|| Clip { beats: steps * step.song, fade_out: if len < self.len(step) { 0.0 } else { self.fade_out }, ..self.clone() })
    }

    /// Takes at least `by` off the start, or `None` if nothing's left.
    fn drop_start(&self, by: usize, step: Step) -> Option<Clip> {
        let steps = by.div_ceil(step.mix);
        let all = self.len(step) / step.mix;
        (steps < all).then(|| Clip {
            first: self.first + steps * step.song,
            beats: (all - steps) * step.song,
            at: self.at + steps * step.mix,
            fade_in: if by > 0 { 0.0 } else { self.fade_in },
            ..self.clone()
        })
    }

    /// Cuts it in two at the nearest beat to `at` where that's possible.
    pub fn split(&self, at: f64, step: Step, id: u64) -> Option<(Clip, Clip)> {
        let into = ((at - self.at as f64) / step.mix as f64).round();
        if into < 1.0 || into as usize * step.mix >= self.len(step) {
            return None;
        }
        let into = into as usize * step.mix;
        Some((self.keep_start(into, step)?, Clip { id, ..self.drop_start(into, step)? }))
    }
}

/// Clears whatever is under the clips `over`, trimming or splitting it.
pub fn cover(clips: &mut Vec<Clip>, over: &[u64], step: impl Fn(&Clip) -> Step, next_id: &mut u64) {
    let top: Vec<(usize, usize, usize)> = clips.iter().filter(|c| over.contains(&c.id)).map(|c| (c.track, c.at, c.end(step(c)))).collect();
    let mut out = Vec::with_capacity(clips.len());
    for clip in clips.drain(..) {
        if over.contains(&clip.id) {
            out.push(clip);
            continue;
        }
        let (track, id, step) = (clip.track, clip.id, step(&clip));
        let mut left = vec![clip];
        for (_, from, to) in top.iter().filter(|t| t.0 == track) {
            left = left
                .into_iter()
                .flat_map(|c| {
                    if c.end(step) <= *from || c.at >= *to {
                        return [Some(c), None];
                    }
                    let before = (c.at < *from).then(|| c.keep_start(from - c.at, step)).flatten();
                    let after = (c.end(step) > *to).then(|| c.drop_start(to - c.at, step)).flatten();
                    [before, after]
                })
                .flatten()
                .collect();
        }
        for (i, mut c) in left.into_iter().enumerate() {
            c.id = id;
            if i > 0 {
                c.id = *next_id;
                *next_id += 1;
            }
            out.push(c);
        }
    }
    *clips = out;
}

/// After a change of tempo, songs may play at double or half time to suit it,
/// so clips change length. Keeps the gaps on each track as they were.
pub fn refit(clips: &mut [Clip], before: impl Fn(&Clip) -> Step, after: impl Fn(&Clip) -> Step) {
    let mut order: Vec<usize> = (0..clips.len()).collect();
    order.sort_by_key(|i| (clips[*i].track, clips[*i].at));
    // The track, and the last clip's end before and after.
    let mut last = (usize::MAX, 0, 0);
    for i in order {
        let c = &mut clips[i];
        let old_end = c.end(before(c));
        if c.track == last.0 {
            c.at = c.at.saturating_sub(last.1) + last.2;
        }
        last = (c.track, old_end, c.end(after(c)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVEN: Step = Step { song: 1, mix: 1 };
    const HALF: Step = Step { song: 1, mix: 2 };

    fn clip(id: u64, at: usize, beats: usize, track: usize) -> Clip {
        Clip { id, media: 1, first: 100, beats, stems: MUSIC, at, track, volume: 0.0, fade_in: 0.0, fade_out: 0.0 }
    }

    fn brief(clips: &[Clip]) -> Vec<(u64, usize, usize, usize)> {
        clips.iter().map(|c| (c.id, c.at, c.first, c.beats)).collect()
    }

    #[test]
    fn songs_step_in_time_with_the_mix() {
        assert_eq!(Step::of(100.0, 100.0), EVEN);
        assert_eq!(Step::of(66.0, 130.0), HALF);
        assert_eq!(Step::of(130.0, 66.0), Step { song: 2, mix: 1 });
    }

    #[test]
    fn covering_trims_splits_and_removes() {
        let mut next = 50;
        let mut clips = vec![clip(1, 0, 10, 0), clip(2, 10, 20, 0), clip(3, 30, 4, 0), clip(4, 0, 40, 1), clip(9, 8, 6, 0)];
        cover(&mut clips, &[9], |_| EVEN, &mut next);
        assert_eq!(brief(&clips), [(1, 0, 100, 8), (2, 14, 104, 16), (3, 30, 100, 4), (4, 0, 100, 40), (9, 8, 100, 6)]);
        clips[4].at = 18;
        cover(&mut clips, &[9], |_| EVEN, &mut next);
        assert_eq!(brief(&clips)[1..3], [(2, 14, 104, 4), (50, 24, 114, 6)]);
        clips[5].at = 29;
        cover(&mut clips, &[9], |_| EVEN, &mut next);
        assert!(clips.iter().all(|c| c.id != 3), "wholly covered");
    }

    #[test]
    fn half_time_clips_only_cut_on_their_own_beats() {
        let c = clip(1, 0, 10, 0);
        assert_eq!(c.len(HALF), 20);
        let (a, b) = c.split(7.2, HALF, 2).unwrap();
        assert_eq!(brief(&[a, b]), [(1, 0, 100, 4), (2, 8, 104, 6)]);
        assert!(c.split(0.4, HALF, 2).is_none() && c.split(19.9, HALF, 2).is_none());
        // Covering an odd beat clears the whole of the clip's own beat.
        let mut clips = vec![c, Clip { beats: 3, ..clip(9, 5, 3, 0) }];
        cover(&mut clips, &[9], |c| if c.id == 9 { EVEN } else { HALF }, &mut 3);
        assert_eq!(brief(&clips), [(1, 0, 100, 2), (3, 8, 104, 6), (9, 5, 100, 3)]);
    }

    #[test]
    fn a_new_tempo_keeps_joins_and_gaps() {
        let mut clips = vec![clip(1, 0, 10, 0), clip(2, 10, 5, 0), clip(3, 20, 5, 0), clip(4, 7, 5, 1)];
        refit(&mut clips, |_| EVEN, |_| HALF);
        assert_eq!(clips.iter().map(|c| c.at).collect::<Vec<_>>(), [0, 20, 35, 7]);
    }
}
