//! Plays songs and mixes through the default speakers.

use std::{
    num::NonZero,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use rodio::{DeviceSinkBuilder, MixerDeviceSink, Source};
use rusty_mixer::{
    audio::RATE,
    live::{BLOCK, Mixer, Score},
};

/// Interleaved samples, ready to play.
#[derive(Clone)]
pub struct Track {
    pub samples: Arc<[f32]>,
    pub channels: u16,
    pub rate: u32,
}

impl Track {
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / self.channels.max(1) as f64 / self.rate.max(1) as f64
    }

    /// The sample index of the frame at `t` seconds, within the track.
    fn index(&self, t: f64) -> usize {
        let frame = (t.max(0.0) * self.rate as f64) as usize;
        (frame * self.channels as usize).min(self.samples.len())
    }
}

/// What is playing: a song from the project, or the timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Media(u64),
    Mix,
}

struct Playing {
    what: What,
    from: f64,
    to: f64,
}

/// What the speakers' thread and the window both use.
#[derive(Default)]
struct Shared {
    score: Mutex<Arc<Score>>,
    /// The frame being played.
    at: AtomicUsize,
    /// One more than the frame to jump to, or 0.
    jump: AtomicUsize,
    /// The loudest sample lately, as bits.
    peak: AtomicU32,
}

#[derive(Default)]
pub struct Player {
    shared: Arc<Shared>,
    sink: Option<MixerDeviceSink>,
    player: Option<rodio::Player>,
    playing: Option<Playing>,
}

impl Player {
    /// Plays `track` from `from` to `to` seconds, stopping anything else.
    pub fn play(&mut self, what: What, track: &Track, from: f64, to: f64) -> Result<(), String> {
        let (Some(channels), Some(rate)) = (NonZero::new(track.channels), NonZero::new(track.rate)) else {
            return Err("this sound has no channels".into());
        };
        let to = to.min(track.seconds());
        let stretch = Stretch {
            samples: track.samples.clone(),
            at: track.index(from),
            end: track.index(to),
            channels,
            rate,
        };
        self.start(stretch, Playing { what, from, to })
    }

    /// Plays the timeline from this frame. It keeps up with [`Self::set_score`].
    pub fn play_mix(&mut self, at: usize) -> Result<(), String> {
        let score = self.shared.score.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.shared.at.store(at, Relaxed);
        self.shared.jump.store(0, Relaxed);
        let live = Live { shared: self.shared.clone(), mixer: Mixer::new(score, at), block: [0.0; BLOCK * 2], next: BLOCK * 2 };
        self.start(live, Playing { what: What::Mix, from: 0.0, to: 0.0 })
    }

    fn start(&mut self, source: impl Source + Send + 'static, playing: Playing) -> Result<(), String> {
        self.stop();
        if self.sink.is_none() {
            let mut sink = DeviceSinkBuilder::open_default_sink().map_err(|e| format!("can't open the speakers: {e}"))?;
            sink.log_on_drop(false);
            self.sink = Some(sink);
        }
        let Some(sink) = &self.sink else { return Ok(()) };
        let player = rodio::Player::connect_new(sink.mixer());
        player.append(source);
        self.player = Some(player);
        self.playing = Some(playing);
        Ok(())
    }

    /// Changes what the timeline plays, even while it's playing.
    pub fn set_score(&mut self, score: Score) {
        *self.shared.score.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(score);
    }

    /// Carries on from another frame of the timeline.
    pub fn jump(&mut self, at: usize) {
        self.shared.jump.store(at + 1, Relaxed);
        self.shared.at.store(at, Relaxed);
    }

    /// The loudest the timeline has been since last asked: 1 is the most.
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.shared.peak.swap(0, Relaxed))
    }

    pub fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
        self.playing = None;
    }

    /// What is playing, and where it has got to, in seconds of its track.
    pub fn position(&mut self) -> Option<(What, f64)> {
        let player = self.player.as_ref()?;
        if player.empty() {
            self.stop();
            return None;
        }
        let p = self.playing.as_ref()?;
        if p.what == What::Mix {
            return Some((What::Mix, self.shared.at.load(Relaxed) as f64 / RATE as f64));
        }
        Some((p.what, (p.from + player.get_pos().as_secs_f64()).min(p.to)))
    }
}

/// The timeline, as a source the speakers can play.
struct Live {
    shared: Arc<Shared>,
    mixer: Mixer,
    block: [f32; BLOCK * 2],
    next: usize,
}

impl Iterator for Live {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.next == self.block.len() {
            let score = self.shared.score.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match self.shared.jump.swap(0, Relaxed) {
                0 => self.mixer.score = score,
                at => self.mixer = Mixer::new(score, at - 1),
            }
            if self.mixer.at() >= self.mixer.score.end() {
                return None;
            }
            self.shared.at.store(self.mixer.at(), Relaxed);
            self.mixer.next(&mut self.block);
            let peak = self.block.iter().fold(0.0f32, |p, s| p.max(s.abs()));
            // Bits of positive numbers are in the same order as the numbers.
            self.shared.peak.fetch_max(peak.to_bits(), Relaxed);
            self.next = 0;
        }
        self.next += 1;
        Some(self.block[self.next - 1])
    }
}

impl Source for Live {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZero<u16> {
        const { NonZero::new(2).unwrap() }
    }

    fn sample_rate(&self) -> NonZero<u32> {
        const { NonZero::new(RATE).unwrap() }
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Part of a track, as a source the speakers can play.
struct Stretch {
    samples: Arc<[f32]>,
    at: usize,
    end: usize,
    channels: NonZero<u16>,
    rate: NonZero<u32>,
}

impl Iterator for Stretch {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at >= self.end {
            return None;
        }
        let sample = self.samples.get(self.at).copied();
        self.at += 1;
        sample
    }
}

impl Source for Stretch {
    fn current_span_len(&self) -> Option<usize> {
        Some(self.end.saturating_sub(self.at))
    }

    fn channels(&self) -> NonZero<u16> {
        self.channels
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        let frames = self.end.saturating_sub(self.at) / self.channels.get() as usize;
        Some(Duration::from_secs_f64(frames as f64 / self.rate.get() as f64))
    }
}
