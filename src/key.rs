//! Musical key detection and matching.

use rustfft::{FftPlanner, num_complex::Complex};

use crate::audio::RATE;

const NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
// Krumhansl-Kessler: how strongly each note belongs to a major/minor key.
const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Key {
    /// 0 = C, 1 = C#, ...
    pub root: usize,
    pub minor: bool,
    /// How far the recording is from standard tuning, in semitones (±0.5).
    pub tuning: f64,
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {}", NAMES[self.root], if self.minor { "minor" } else { "major" })
    }
}

impl Key {
    /// Detect the key of interleaved stereo audio (best without drums).
    pub fn detect(samples: &[f32]) -> Key {
        const N: usize = 16384;
        let fft = FftPlanner::new().plan_fft_forward(N);
        let bin_hz = RATE as f64 / N as f64;
        // Peaks between 100 Hz and 2 kHz, as (semitones above C, strength).
        let mut notes: Vec<(f64, f64)> = Vec::new();
        for chunk in samples.as_chunks::<{ N * 2 }>().0 {
            let mut buf: Vec<Complex<f32>> = (0..N)
                .map(|i| {
                    let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos();
                    Complex::new((chunk[i * 2] + chunk[i * 2 + 1]) * w, 0.0)
                })
                .collect();
            fft.process(&mut buf);
            let mag: Vec<f64> = buf[..N / 8].iter().map(|c| c.norm() as f64).collect();
            let loudest = mag.iter().cloned().fold(0.0, f64::max);
            if loudest < 1e-3 {
                continue;
            }
            for i in (100.0 / bin_hz) as usize..(2000.0 / bin_hz) as usize {
                let (a, b, c) = (mag[i - 1], mag[i], mag[i + 1]);
                if b > a && b >= c && b > loudest * 0.03 {
                    // Fit a parabola through the peak for a finer frequency.
                    let nudge = 0.5 * (a - c) / (a - 2.0 * b + c);
                    let hz = (i as f64 + nudge) * bin_hz;
                    notes.push((12.0 * (hz / 440.0).log2() + 69.0, (b / loudest).sqrt()));
                }
            }
        }
        // Average distance from the nearest note, as an angle so ±0.5 wraps.
        let (mut s, mut c) = (0.0, 0.0);
        for (note, w) in &notes {
            let (sin, cos) = (note * std::f64::consts::TAU).sin_cos();
            s += w * sin;
            c += w * cos;
        }
        let tuning = s.atan2(c) / std::f64::consts::TAU;
        let mut chroma = [0.0; 12];
        for (note, w) in &notes {
            chroma[((note - tuning).round() as i64).rem_euclid(12) as usize] += w;
        }
        let (mut best, mut key) = (f64::MIN, Key { root: 0, minor: false, tuning });
        for root in 0..12 {
            for (minor, profile) in [(false, &MAJOR), (true, &MINOR)] {
                let score = correlation(&chroma, profile, root);
                if score > best {
                    (best, key) = (score, Key { root, minor, tuning });
                }
            }
        }
        key
    }

    /// Smallest pitch shift, in semitones, that makes this key sit well with
    /// `other`. Keys next to each other on the circle of fifths share six of
    /// their seven notes, so a perfect match isn't worth a big shift.
    pub fn shift_to(&self, other: &Key) -> f64 {
        let cost = |shift: i32| {
            let gap = (self.major_root() + shift - other.major_root()).rem_euclid(12);
            let fifths = (gap * 7) % 12;
            fifths.min(12 - fifths) as f64 + 0.4 * shift.abs() as f64
        };
        let shift = (-3..=3).min_by(|a, b| cost(*a).total_cmp(&cost(*b))).unwrap();
        shift as f64 + other.tuning - self.tuning
    }

    /// The major key with the same notes (A minor -> C major).
    fn major_root(&self) -> i32 {
        self.root as i32 + if self.minor { 3 } else { 0 }
    }
}

/// How much of each of the 12 notes is heard, after shifting by `shift`
/// semitones. Coarser than `Key::detect`, but works on a single bar.
pub fn chroma(samples: &[f32], shift: f64) -> [f64; 12] {
    const N: usize = 16384;
    let fft = FftPlanner::new().plan_fft_forward(N);
    let bin_hz = RATE as f64 / N as f64;
    let mut out = [0.0; 12];
    for chunk in samples.as_chunks::<{ N * 2 }>().0 {
        let mut buf: Vec<Complex<f32>> = (0..N)
            .map(|i| {
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos();
                Complex::new((chunk[i * 2] + chunk[i * 2 + 1]) * w, 0.0)
            })
            .collect();
        fft.process(&mut buf);
        for (i, bin) in buf.iter().enumerate().take((1500.0 / bin_hz) as usize).skip((100.0 / bin_hz) as usize) {
            let note = 12.0 * (i as f64 * bin_hz / 440.0).log2() + 69.0 + shift;
            out[(note.round() as i64).rem_euclid(12) as usize] += bin.norm() as f64;
        }
    }
    out
}

/// -1..=1: how alike two sets of notes are.
pub fn similarity(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    correlation(a, b, 0)
}

fn correlation(chroma: &[f64; 12], profile: &[f64; 12], root: usize) -> f64 {
    let (cm, pm) = (chroma.iter().sum::<f64>() / 12.0, profile.iter().sum::<f64>() / 12.0);
    let (mut top, mut cc, mut pp) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        let (c, p) = (chroma[(i + root) % 12] - cm, profile[i] - pm);
        top += c * p;
        cc += c * c;
        pp += p * p;
    }
    top / (cc * pp).sqrt().max(1e-12)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chords as plain sine waves, `tuning` semitones sharp.
    fn chords(chords: &[[i32; 3]], tuning: f64) -> Vec<f32> {
        let mut out = Vec::new();
        for chord in chords {
            for i in 0..RATE as usize * 2 {
                let t = i as f64 / RATE as f64;
                let s: f64 = chord
                    .iter()
                    .map(|n| {
                        let hz = 440.0 * 2f64.powf((*n as f64 + tuning - 69.0) / 12.0);
                        (std::f64::consts::TAU * hz * t).sin() * 0.2
                    })
                    .sum();
                out.extend([s as f32; 2]);
            }
        }
        out
    }

    #[test]
    fn detects_key_and_tuning() {
        // G C D G
        let k = Key::detect(&chords(&[[55, 59, 62], [60, 64, 67], [62, 66, 69], [55, 59, 62]], 0.3));
        assert_eq!((k.root, k.minor), (7, false));
        assert!((k.tuning - 0.3).abs() < 0.05, "tuning {}", k.tuning);
    }

    #[test]
    fn picks_small_shifts() {
        let key = |root, minor| Key { root, minor, tuning: 0.0 };
        assert_eq!(key(7, false).shift_to(&key(0, true)), 1.0); // G -> next door to Cm
        assert_eq!(key(9, true).shift_to(&key(0, false)), 0.0); // Am and C share notes
    }
}
