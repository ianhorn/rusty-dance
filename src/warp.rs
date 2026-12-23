//! Bends audio in time so its beats land on a steady grid, optionally
//! changing its pitch.

use signalsmith_stretch::Stretch;

use crate::audio::RATE;

pub struct Warp<'a> {
    /// Where each beat is in the source, in seconds.
    pub beats: &'a [f64],
    /// Seconds per beat in the result.
    pub period: f64,
    /// Pitch change in semitones.
    pub shift: f64,
    /// Drums need short windows to stay punchy; notes need long ones.
    pub drums: bool,
    /// Keep a singer's natural tone when the pitch changes.
    pub voice: bool,
    /// Extra audio to render before the first beat and after the last,
    /// in frames, for crossfading.
    pub pad: usize,
}

impl Warp<'_> {
    /// Source time for a result time (both in seconds from the first beat).
    fn source_time(&self, t: f64) -> f64 {
        let pos = t / self.period;
        let i = (pos.floor().max(0.0) as usize).min(self.beats.len() - 2);
        self.beats[i] + (pos - i as f64) * (self.beats[i + 1] - self.beats[i])
    }

    /// Render from the first beat to the last, plus padding. Interleaved stereo.
    pub fn render(&self, source: &[f32]) -> Vec<f32> {
        const BLOCK: usize = 256;
        let rate = RATE as f64;
        let mut stretch = if self.drums {
            Stretch::new(2, (rate * 0.05) as usize, (rate * 0.0125) as usize)
        } else {
            Stretch::preset_default(2, RATE)
        };
        if self.shift.abs() > 0.01 {
            stretch.set_transpose_factor_semitones(self.shift as f32, Some(8000.0 / RATE as f32));
            if self.voice {
                stretch.set_formant_factor(1.0, true);
            }
        }
        let ahead = stretch.input_latency() as i64;
        let delay = stretch.output_latency();
        // The stretcher works around a point `ahead` frames behind its input
        // and hands the result back `delay` frames late; account for both.
        let input_at = |frame: usize| {
            let t = (frame as f64 - self.pad as f64) / rate;
            (self.source_time(t) * rate).round() as i64 + ahead
        };
        let fetch = |from: i64, to: i64| -> Vec<f32> {
            let mut out = Vec::with_capacity((to - from).max(0) as usize * 2);
            for f in from..to {
                for c in 0..2 {
                    let sample = usize::try_from(f * 2 + c).ok().and_then(|i| source.get(i));
                    out.push(sample.copied().unwrap_or(0.0));
                }
            }
            out
        };

        let beats = (self.beats.len() - 1) as f64;
        let frames = (beats * self.period * rate).round() as usize + 2 * self.pad;
        let start = input_at(0);
        let speed = (self.beats[1] - self.beats[0]) / self.period;
        stretch.seek(fetch(start - 2 * ahead - BLOCK as i64, start), speed);

        let mut out = vec![0.0; (frames + delay).next_multiple_of(BLOCK) * 2];
        for (i, block) in out.chunks_mut(BLOCK * 2).enumerate() {
            let input = fetch(input_at(i * BLOCK), input_at((i + 1) * BLOCK));
            stretch.process(input, block);
        }
        out.drain(..delay * 2);
        out.truncate(frames * 2);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clicks at drifting beat times must come out exactly on the grid.
    #[test]
    fn beats_land_on_grid() {
        for drums in [true, false] {
            let mut beats = vec![1.0];
            for i in 0..32 {
                beats.push(beats[i] + 0.9 + 0.03 * (i as f64 / 5.0).sin());
            }
            let mut source = vec![0.0f32; 40 * RATE as usize * 2];
            for b in &beats {
                let at = (b * RATE as f64) as usize;
                for i in 0..200 {
                    let s = (i as f32 * 0.3).sin() * (1.0 - i as f32 / 200.0);
                    source[(at + i) * 2] = s;
                    source[(at + i) * 2 + 1] = s;
                }
            }
            let pad = 4410;
            let period = 0.65;
            let out = Warp { beats: &beats, period, shift: 0.0, drums, voice: false, pad }.render(&source);
            for i in 1..32 {
                let expect = pad as f64 + i as f64 * period * RATE as f64 + 60.0;
                let from = expect as usize - 8000;
                // Centre of energy around the expected click.
                let (mut sum, mut at) = (0.0, 0.0);
                for f in from..from + 16000 {
                    let e = (out[f * 2] as f64).powi(2);
                    sum += e;
                    at += e * f as f64;
                }
                let error_ms = (at / sum - expect) / RATE as f64 * 1000.0;
                assert!(sum > 0.1, "click {i} vanished");
                assert!(error_ms.abs() < 6.0, "drums={drums} click {i} off by {error_ms:.1} ms");
            }
        }
    }
}
