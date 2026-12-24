//! Renders a plan to audio.

use std::thread;

use anyhow::Result;

use crate::{
    audio::RATE,
    grid,
    plan::{Clip, Part},
    song::Song,
    warp::Warp,
};

/// Crossfade length, in frames (about 25 ms).
const FADE: usize = 1100;

/// Target loudness of each part, in dB.
pub(crate) fn target_level(part: Part) -> f64 {
    match part {
        Part::Drums => -17.0,
        Part::Bass => -19.0,
        Part::Other => -20.0,
        Part::Vocals => -18.0,
    }
}

pub struct Settings {
    pub bpm: f64,
    /// Pitch change for each song, in semitones.
    pub shifts: Vec<f64>,
    pub ending: Ending,
    /// Beats of the mix to mark with a breath of near-silence, then a punch.
    pub accents: Vec<usize>,
}

pub enum Ending {
    /// Fade over the last four bars.
    Fade,
    /// Stop on the first beat of this bar, and let it ring for some seconds.
    Hit { bar: usize, ring: f64 },
}

/// Render to interleaved stereo.
pub fn render(songs: &[Song], clips: &[Clip], settings: &Settings) -> Result<Vec<f32>> {
    let bar = 4.0 * 60.0 / settings.bpm * RATE as f64;
    let bars = clips.iter().map(|c| c.at_bar + c.bars).max().unwrap_or(0);
    // Leading fade room, then the music.
    let mut out = vec![0.0f32; ((bars as f64 * bar) as usize + 2 * FADE) * 2];

    // Each stem is read once and shared by its clips; stems run in parallel.
    let mut jobs = Vec::new();
    for song in 0..songs.len() {
        for part in Part::ALL {
            let mine: Vec<&Clip> =
                clips.iter().filter(|c| c.song == song && c.part == part).collect();
            if !mine.is_empty() {
                jobs.push((song, part, mine));
            }
        }
    }
    let rendered = thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .into_iter()
            .map(|(song, part, mine)| {
                scope.spawn(move || -> Result<Vec<(&Clip, Vec<f32>)>> {
                    let source = songs[song].stem(part.stem())?;
                    let shift = settings.shifts[song];
                    Ok(mine
                        .into_iter()
                        .map(|c| (c, render_clip(&songs[song], c, &source, settings.bpm, shift)))
                        .collect())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("render thread crashed")).collect::<Vec<_>>()
    });

    for stem in rendered {
        for (clip, audio) in stem? {
            let at = (clip.at_bar as f64 * bar).round() as usize + FADE;
            // A long fade-in can start before the mix does; skip that part.
            let pad = pad(clip, settings.bpm);
            let skip = pad.saturating_sub(at);
            let from = (at + skip - pad) * 2;
            for (o, s) in out[from..].iter_mut().zip(&audio[skip * 2..]) {
                *o += s;
            }
        }
    }
    for beat in &settings.accents {
        accent(&mut out, FADE + (*beat as f64 * bar / 4.0) as usize, (bar / 4.0) as usize);
    }
    match settings.ending {
        Ending::Fade => fade_out(&mut out, (4.0 * bar) as usize),
        Ending::Hit { bar: at, ring } => {
            let ring = (ring * RATE as f64) as usize;
            final_hit(&mut out, (at as f64 * bar) as usize + FADE, (bar / 4.0) as usize, ring)
        }
    }
    limit(&mut out);
    Ok(out)
}

/// Extra frames rendered on each side of a clip for its fades.
fn pad(clip: &Clip, bpm: f64) -> usize {
    ((clip.overlap_beats * 60.0 / bpm * RATE as f64) as usize).max(FADE)
}

fn render_clip(song: &Song, clip: &Clip, source: &[f32], bpm: f64, shift: f64) -> Vec<f32> {
    let per_bar = grid::beats_per_bar(song.bpm, bpm);
    let last = (clip.from_beat + clip.bars * per_bar).min(song.grid.len() - 1);
    let drums = clip.part == Part::Drums;
    let mut audio = Warp {
        beats: &song.grid[clip.from_beat..=last],
        period: 240.0 / bpm / per_bar as f64,
        shift: if drums { 0.0 } else { shift },
        drums,
        voice: clip.part == Part::Vocals,
        pad: pad(clip, bpm),
    }
    .render(source);

    let level = if clip.natural { song.loudness(clip.part.stem()) } else { rms_db(&audio) };
    // Don't boost very quiet stems so far that their background noise shows.
    let gain_db = (target_level(clip.part) - level).min(14.0) + clip.gain_db;
    let gain = 10f64.powf(gain_db / 20.0) as f32;
    let frames = audio.len() / 2;
    for (i, frame) in audio.chunks_mut(2).enumerate() {
        // Fades finish just before the beat, so its attack stays intact. A
        // quick fade-out also ends by the beat; a long one starts there.
        let pad = pad(clip, bpm);
        let tail = frames - 1 - i;
        let edge = i.min(if pad > FADE { tail } else { tail.saturating_sub(FADE) });
        let fade = (edge as f32 / (pad as f32 * 0.8)).min(1.0);
        let curve = (fade * std::f32::consts::FRAC_PI_2).sin();
        frame.iter_mut().for_each(|s| *s *= gain * curve);
    }
    audio
}

pub fn rms_db(samples: &[f32]) -> f64 {
    let mean = samples.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / samples.len().max(1) as f64;
    10.0 * (mean + 1e-12).log10()
}

fn fade_out(out: &mut [f32], frames: usize) {
    let total = out.len() / 2;
    let start = total.saturating_sub(frames);
    for (i, frame) in out.chunks_mut(2).enumerate().skip(start) {
        let left = (total - i) as f32 / frames as f32;
        frame.iter_mut().for_each(|s| *s *= left * left);
    }
}

/// Drop out for the half beat before `at`, then hit a little harder.
fn accent(out: &mut [f32], at: usize, beat: usize) {
    const EDGE: usize = 440; // 10 ms
    let from = at.saturating_sub(beat / 2);
    for (i, frame) in out.chunks_mut(2).enumerate().take(at + beat).skip(from) {
        let gain = if i < at {
            // Down quickly, and back up just before the beat.
            let edge = (i - from).min((at - 1 - i).saturating_sub(EDGE / 4));
            1.0 - 0.94 * (edge as f32 / EDGE as f32).min(1.0)
        } else {
            1.0 + 0.35 * (1.0 - (i - at) as f32 / beat as f32)
        };
        frame.iter_mut().for_each(|s| *s *= gain);
    }
}

/// End on the beat at `at`: play just that hit, then let it ring in a reverb
/// so the finish sounds deliberate rather than cut off.
fn final_hit(out: &mut Vec<f32>, at: usize, beat: usize, ring: usize) {
    out.resize((at + ring) * 2, 0.0);
    let hold = beat * 6 / 10;
    let mut send = vec![0.0f32; ring * 2];
    for (i, frame) in out[at * 2..].chunks_mut(2).enumerate() {
        let left = (1.0 - i as f32 / hold as f32).max(0.0);
        let dry = left.sqrt();
        for c in 0..2 {
            frame[c] *= dry;
            send[i * 2 + c] = frame[c];
        }
    }
    // A small Schroeder reverb: parallel echoes with unrelated delays,
    // slightly different on each side for width.
    for c in 0..2 {
        for delay in [1427, 1637, 1811, 1987, 2207, 2393] {
            let delay = delay + c * 23;
            // Each echo path falls 60 dB in 1.8 seconds.
            let feedback = 10f32.powf(-3.0 * delay as f32 / (1.8 * RATE as f32));
            let mut line = vec![0.0f32; delay];
            let mut smooth = 0.0;
            for i in 0..ring {
                let echo = line[i % delay];
                smooth += 0.55 * (echo - smooth); // high notes die first
                line[i % delay] = send[i * 2 + c] + smooth * feedback;
                let end = ((ring - i) as f32 / (ring as f32 * 0.4)).min(1.0);
                out[(at + i) * 2 + c] += echo * 0.16;
                if end < 1.0 && delay == 2393 + c * 23 {
                    out[(at + i) * 2 + c] *= end; // last path: finish at silence
                }
            }
        }
    }
}

/// Keep peaks under the ceiling by turning down smoothly just before them,
/// rather than clipping.
pub fn limit(out: &mut [f32]) {
    const CEILING: f32 = 0.89; // -1 dB
    const AHEAD: usize = 220; // 5 ms
    const RELEASE: f32 = 1.0 / (0.15 * RATE as f32);
    let need: Vec<f32> = out
        .chunks(2)
        .map(|f| (CEILING / f[0].abs().max(f[1].abs()).max(1e-9)).min(1.0))
        .collect();
    // Lowest gain needed over the next AHEAD frames...
    let mut gain: Vec<f32> = (0..need.len())
        .map(|i| need[i..(i + AHEAD).min(need.len())].iter().cloned().fold(1.0, f32::min))
        .collect();
    // ...recovering slowly...
    let mut current = 1.0f32;
    for g in &mut gain {
        current = g.min(current + (1.0 - current) * RELEASE);
        *g = current;
    }
    // ...and easing in, by averaging the last AHEAD frames.
    let mut sum = AHEAD as f64;
    for i in 0..gain.len() {
        sum += gain[i] as f64 - if i >= AHEAD { gain[i - AHEAD] as f64 } else { 1.0 };
        let g = (sum / AHEAD as f64) as f32;
        out[i * 2] *= g;
        out[i * 2 + 1] *= g;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_on_a_hit() {
        let mut a: Vec<f32> = (0..400_000).map(|i| (i as f32 * 0.03).sin() * 0.3).collect();
        let (at, ring) = (88_200, 66_150);
        let before = a[..at * 2].to_vec();
        final_hit(&mut a, at, 28_000, ring);
        assert_eq!(a.len(), (at + ring) * 2);
        assert_eq!(a[..at * 2], before);
        let level = |from: usize, len: usize| rms_db(&a[(at + from) * 2..(at + from + len) * 2]);
        assert!(level(0, 4000) > -20.0, "the hit is there");
        assert!(level(24_000, 4000) > -50.0, "it rings");
        assert!(level(ring - 500, 500) < -50.0, "it ends in silence");
    }

    #[test]
    fn limiter_holds_ceiling_and_leaves_quiet_audio_alone() {
        let mut a: Vec<f32> = (0..88200).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        a[40000..44000].iter_mut().for_each(|s| *s *= 5.0);
        let before = a.clone();
        limit(&mut a);
        assert!(a.iter().all(|s| s.abs() < 0.9));
        assert!(a[..30000].iter().zip(&before).all(|(x, y)| (x - y).abs() < 1e-4));
    }
}
