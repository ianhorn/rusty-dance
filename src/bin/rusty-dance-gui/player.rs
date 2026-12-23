//! Plays songs and mixes through the default speakers.

use std::{num::NonZero, sync::Arc, time::Duration};

use rodio::{DeviceSinkBuilder, MixerDeviceSink, Source};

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

/// What is playing, so its waveform can show where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Song(u64),
    Mix,
}

struct Playing {
    what: What,
    from: f64,
    to: f64,
}

#[derive(Default)]
pub struct Player {
    sink: Option<MixerDeviceSink>,
    player: Option<rodio::Player>,
    playing: Option<Playing>,
}

impl Player {
    /// Plays `track` from `from` to `to` seconds, stopping anything else.
    pub fn play(&mut self, what: What, track: &Track, from: f64, to: f64) -> Result<(), String> {
        self.stop();
        if self.sink.is_none() {
            let mut sink = DeviceSinkBuilder::open_default_sink().map_err(|e| format!("can't open the speakers: {e}"))?;
            sink.log_on_drop(false);
            self.sink = Some(sink);
        }
        let Some(sink) = &self.sink else { return Ok(()) };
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
        let player = rodio::Player::connect_new(sink.mixer());
        player.append(stretch);
        self.player = Some(player);
        self.playing = Some(Playing { what, from, to });
        Ok(())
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
        Some((p.what, (p.from + player.get_pos().as_secs_f64()).min(p.to)))
    }

    pub fn is_playing(&mut self, what: What) -> bool {
        self.position().is_some_and(|(w, _)| w == what)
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
