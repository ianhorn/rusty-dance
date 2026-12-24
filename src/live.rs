//! Plays an arrangement as it's edited. Each stretch of a stem is bent to the
//! tempo once, in advance; putting them together is then quick enough to do
//! while listening. Exports go through the same code, so they sound the same.

use std::sync::Arc;

use crate::{
    audio::RATE,
    grid, mix,
    plan::Part,
    song::Song,
    warp::Warp,
};

/// Extra frames rendered either side of a stretch, for clean edges (25 ms).
pub const PAD: usize = 1100;
/// Frames mixed at a time.
pub const BLOCK: usize = 256;

/// A stretch of one stem on the mix's beat, with [`PAD`] frames either side.
/// Interleaved stereo.
pub fn stretch(song: &Song, part: Part, first: usize, beats: usize, source: &[f32], bpm: f64, shift: f64) -> Vec<f32> {
    let last = (first + beats).min(song.grid.len() - 1);
    let first = first.min(last - 1);
    let drums = part == Part::Drums;
    Warp {
        beats: &song.grid[first..=last],
        period: 240.0 / bpm / grid::beats_per_bar(song.bpm, bpm) as f64,
        shift: if drums { 0.0 } else { shift },
        drums,
        voice: part == Part::Vocals,
        pad: PAD,
    }
    .render(source)
}

/// How much louder to play a stem so that songs sit well together, in dB.
/// Never so much that a quiet stem's background noise shows.
pub fn level(song: &Song, part: Part) -> f64 {
    (mix::target_level(part) - song.loudness(part.stem())).min(14.0)
}

/// The same for [`Song::backing`]: as loud as its bass and other would be.
pub fn backing_level(song: &Song) -> f64 {
    let sum = |a: f64, b: f64| 10.0 * (10f64.powf(a / 10.0) + 10f64.powf(b / 10.0)).log10();
    let target = sum(mix::target_level(Part::Bass), mix::target_level(Part::Other));
    (target - sum(song.loudness("bass"), song.loudness("other"))).min(14.0)
}

/// Some sound, and when to play it. Times are in frames.
#[derive(Clone)]
pub struct Voice {
    pub sound: Arc<Vec<f32>>,
    /// Where in `sound` to start.
    pub from: usize,
    /// When it starts in the mix.
    pub at: usize,
    pub frames: usize,
    pub gain: f32,
    pub fade_in: usize,
    pub fade_out: usize,
}

impl Voice {
    /// How loud it is `t` frames after it starts. With no fade, the edges are
    /// just softened: before the first beat, so its attack stays intact.
    fn envelope(&self, t: isize) -> f32 {
        let edge = PAD as f32 * 0.8;
        let rise = if self.fade_in > 0 { t as f32 / self.fade_in as f32 } else { (t + PAD as isize) as f32 / edge };
        let left = (self.frames as isize - t) as f32;
        let fall = left / if self.fade_out > 0 { self.fade_out as f32 } else { edge };
        let curve = |x: f32| (x.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin();
        curve(rise) * curve(fall)
    }

    fn add_to(&self, out: &mut [f32], from: usize) {
        let at = self.at as isize;
        let begin = (at - PAD as isize).max(from as isize);
        let end = (at + self.frames as isize).min((from + out.len() / 2) as isize);
        for frame in begin..end {
            let t = frame - at;
            let Ok(source) = usize::try_from(self.from as isize + t) else { continue };
            let Some(sound) = self.sound.get(source * 2..source * 2 + 2) else { continue };
            let gain = self.gain * self.envelope(t);
            let o = (frame as usize - from) * 2;
            out[o] += sound[0] * gain;
            out[o + 1] += sound[1] * gain;
        }
    }
}

/// Everything there is to play.
#[derive(Clone, Default)]
pub struct Score {
    pub voices: Vec<Voice>,
}

impl Score {
    pub fn end(&self) -> usize {
        self.voices.iter().map(|v| v.at + v.frames).max().unwrap_or(0)
    }

    /// From start to finish. Interleaved stereo.
    pub fn render(self) -> Vec<f32> {
        let end = self.end();
        let mut mixer = Mixer::new(Arc::new(self), 0);
        let mut out = Vec::with_capacity((end + BLOCK) * 2);
        let mut block = [0.0; BLOCK * 2];
        while mixer.at() < end {
            mixer.next(&mut block);
            out.extend_from_slice(&block);
        }
        out.truncate(end * 2);
        out
    }
}

/// Mixes a score block by block, turning peaks down rather than clipping them.
pub struct Mixer {
    /// Can be changed at any time.
    pub score: Arc<Score>,
    at: usize,
    /// The block after this one, so its peaks are seen coming.
    ahead: Vec<f32>,
    ahead_gain: f32,
    gain: f32,
}

impl Mixer {
    pub fn new(score: Arc<Score>, at: usize) -> Mixer {
        let mut mixer = Mixer { score, at, ahead: Vec::new(), ahead_gain: 1.0, gain: 1.0 };
        mixer.look_ahead(at);
        mixer.gain = mixer.ahead_gain;
        mixer
    }

    /// The frame the next block starts at.
    pub fn at(&self) -> usize {
        self.at
    }

    fn look_ahead(&mut self, at: usize) {
        const CEILING: f32 = 0.89; // -1 dB
        self.ahead.clear();
        self.ahead.resize(BLOCK * 2, 0.0);
        for voice in &self.score.voices {
            voice.add_to(&mut self.ahead, at);
        }
        let peak = self.ahead.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        self.ahead_gain = (CEILING / peak.max(1e-9)).min(1.0);
    }

    pub fn next(&mut self, out: &mut [f32; BLOCK * 2]) {
        const RELEASE: f32 = BLOCK as f32 / (0.15 * RATE as f32);
        out.copy_from_slice(&self.ahead);
        let needed = self.ahead_gain;
        self.at += BLOCK;
        self.look_ahead(self.at);
        // Both ends of the slope are low enough for this block, so all of it is.
        let end = needed.min(self.ahead_gain).min(self.gain + (1.0 - self.gain) * RELEASE);
        for (i, frame) in out.chunks_mut(2).enumerate() {
            let gain = self.gain + (end - self.gain) * i as f32 / BLOCK as f32;
            frame.iter_mut().for_each(|s| *s *= gain);
        }
        self.gain = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize, loud: f32) -> Arc<Vec<f32>> {
        Arc::new((0..(frames + 2 * PAD) * 2).map(|i| ((i / 2) as f32 * 0.05).sin() * loud).collect())
    }

    fn voice(sound: &Arc<Vec<f32>>, from: usize, at: usize, frames: usize) -> Voice {
        Voice { sound: sound.clone(), from: PAD + from, at, frames, gain: 1.0, fade_in: 0, fade_out: 0 }
    }

    #[test]
    fn peaks_never_clip_and_quiet_sound_is_untouched() {
        let quiet = tone(60_000, 0.4);
        let mut score = Score { voices: vec![voice(&quiet, 0, 0, 60_000)] };
        let alone = score.clone().render();
        assert_eq!(alone[20_000], quiet[20_000 + PAD * 2]);
        for at in [20_000, 20_100, 30_000] {
            score.voices.push(voice(&tone(9_000, 0.8), 0, at, 9_000));
        }
        let mixed = score.render();
        assert_eq!(mixed.len(), 120_000);
        assert!(mixed.iter().all(|s| s.abs() <= 0.891));
        assert_eq!(mixed[..30_000], alone[..30_000]);
    }

    #[test]
    fn starts_in_the_middle_and_fades() {
        let sound = tone(50_000, 0.5);
        let mut v = voice(&sound, 0, 10_000, 50_000);
        v.fade_in = 20_000;
        v.fade_out = 20_000;
        assert_eq!(v.envelope(0), 0.0);
        assert!((v.envelope(10_000) - 0.707).abs() < 0.01);
        assert_eq!(v.envelope(25_000), 1.0);
        assert!((v.envelope(40_000) - 0.707).abs() < 0.01);
        let score = Arc::new(Score { voices: vec![v] });
        let whole = (*score).clone().render();
        let mut mixer = Mixer::new(score, 256 * 100);
        let mut block = [0.0; BLOCK * 2];
        mixer.next(&mut block);
        assert_eq!(block[..], whole[256 * 200..256 * 202]);
    }
}
