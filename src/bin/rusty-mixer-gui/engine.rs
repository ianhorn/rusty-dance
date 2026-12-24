//! Keeps the sound of every clip ready in the background, so the arrangement
//! can be played and changed at once.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, mpsc},
};

use rusty_mixer::{
    audio::RATE,
    grid,
    live::{self, PAD, Score, Voice},
    plan::Part,
    song::Song,
};

use crate::{edit::Stems, project::Loaded};

/// What a span plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sound {
    Stem(Part),
    /// Bass and other as one, taken from the original recording: together with
    /// the drums, this has none of what splitting them apart loses.
    Backing,
}

impl Sound {
    /// What to play for a clip with these pieces switched on.
    pub fn of(song: &Song, stems: Stems) -> Vec<Sound> {
        let on = Part::ALL.into_iter().zip(stems).filter(|(part, on)| *on && song.has(part.stem())).map(|(part, _)| part);
        if song.whole() && stems[..3] == [true; 3] {
            let kept = on.filter(|p| matches!(p, Part::Drums | Part::Vocals)).map(Sound::Stem);
            return kept.chain([Sound::Backing]).collect();
        }
        on.map(Sound::Stem).collect()
    }
}

/// A stretch of one piece of a song, as it should be heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub media: u64,
    pub sound: Sound,
    pub first: usize,
    pub beats: usize,
    /// In beats of the mix.
    pub at: f64,
    pub len: f64,
    /// The tempo it's bent to: the mix's, or its own.
    pub tempo: f64,
    /// In dB, and fades in beats of the mix.
    pub volume: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    /// In semitones.
    pub shift: f64,
}

/// Joins spans that carry straight on from one another, as when a clip was cut
/// but not moved: the edges would be heard otherwise.
pub fn join(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut out: Vec<Span> = Vec::new();
    for s in spans {
        let before = out.iter_mut().find(|b| {
            b.media == s.media
                && b.sound == s.sound
                && (b.at + b.len - s.at).abs() < 1e-4
                && b.first + b.beats == s.first
                && b.volume == s.volume
                && b.shift == s.shift
                && b.tempo == s.tempo
                && b.fade_out == 0.0
                && s.fade_in == 0.0
        });
        match before {
            Some(b) => {
                b.len += s.len;
                b.beats += s.beats;
                b.fade_out = s.fade_out;
            }
            None => out.push(s),
        }
    }
    out
}

/// What makes one rendering of a stem different from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    media: u64,
    sound: Sound,
    tempo: u64,
    shift: u64,
}

/// Part of a stem on the mix's beat.
struct Ready {
    first: usize,
    beats: usize,
    sound: Arc<Vec<f32>>,
}

struct Job {
    key: Key,
    first: usize,
    beats: usize,
    loaded: Arc<Loaded>,
}

struct Done {
    key: Key,
    ready: Ready,
    failed: Option<String>,
}

pub struct Engine {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Done>,
    ready: HashMap<Key, Vec<Ready>>,
    pending: Vec<(Key, usize, usize)>,
    /// What the last score was made from.
    spans: Vec<Span>,
    tempo: f64,
    stale: bool,
    /// How many spans can't be heard yet.
    pub missing: usize,
}

impl Engine {
    pub fn new(wake: impl Fn() + Send + Clone + 'static) -> Engine {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (tx, done) = mpsc::channel();
        let queue = Arc::new(Mutex::new(queue));
        // Each holds a whole stem in memory while it works, so only a few.
        for _ in 0..4 {
            let (queue, tx, wake) = (queue.clone(), tx.clone(), wake.clone());
            std::thread::spawn(move || {
                loop {
                    let Ok(job) = queue.lock().unwrap_or_else(|e| e.into_inner()).recv() else { break };
                    if tx.send(render(job)).is_err() {
                        break;
                    }
                    wake();
                }
            });
        }
        Engine { jobs, done, ready: HashMap::new(), pending: Vec::new(), spans: Vec::new(), tempo: 0.0, stale: true, missing: 0 }
    }

    /// Takes in what's been rendered. Returns why, if any of it failed.
    pub fn collect(&mut self) -> Option<String> {
        let mut failed = None;
        while let Ok(done) = self.done.try_recv() {
            self.pending.retain(|p| *p != (done.key, done.ready.first, done.ready.beats));
            self.ready.entry(done.key).or_default().push(done.ready);
            failed = failed.or(done.failed);
            self.stale = true;
        }
        failed
    }

    /// The score for these spans, if anything has changed since the last one.
    /// Sound that isn't ready is left out, and asked for if `ask`.
    pub fn score(&mut self, spans: Vec<Span>, tempo: f64, songs: impl Fn(u64) -> Option<Arc<Loaded>>, ask: bool) -> Option<Score> {
        if !self.stale && spans == self.spans && tempo == self.tempo && (self.missing == 0 || !ask) {
            return None;
        }
        let (score, missing) = self.build(&spans, tempo, songs, ask);
        (self.spans, self.tempo, self.stale, self.missing) = (spans, tempo, false, missing);
        Some(score)
    }

    /// The score for these spans, and how many of them aren't ready.
    pub fn build(&mut self, spans: &[Span], tempo: f64, songs: impl Fn(u64) -> Option<Arc<Loaded>>, ask: bool) -> (Score, usize) {
        let mut missing = 0;
        let beat = 60.0 / tempo * RATE as f64;
        let frames = |beats: f64| (beats * beat).round() as usize;
        let mut score = Score::default();
        let mut used = Vec::new();
        for s in spans {
            let Some(loaded) = songs(s.media) else {
                missing += 1;
                continue;
            };
            let shift = if s.sound == Sound::Stem(Part::Drums) { 0.0 } else { s.shift };
            let key = Key { media: s.media, sound: s.sound, tempo: s.tempo.to_bits(), shift: shift.to_bits() };
            let covers = |first: usize, beats: usize| first <= s.first && first + beats >= s.first + s.beats;
            let Some(r) = self.ready.get(&key).and_then(|all| all.iter().find(|r| covers(r.first, r.beats))) else {
                missing += 1;
                if ask && !self.pending.iter().any(|(k, first, beats)| *k == key && covers(*first, *beats)) {
                    // Some more on both sides, so it can be lengthened at once.
                    const SPARE: usize = 16;
                    let first = s.first.saturating_sub(SPARE);
                    let last = (s.first + s.beats + SPARE).min(loaded.song.grid.len() - 1).max(s.first + s.beats);
                    self.pending.push((key, first, last - first));
                    let _ = self.jobs.send(Job { key, first, beats: last - first, loaded });
                }
                continue;
            };
            used.push(Arc::as_ptr(&r.sound));
            let song_beat = 240.0 / s.tempo * RATE as f64 / grid::beats_per_bar(loaded.song.bpm, s.tempo) as f64;
            let at = frames(s.at);
            let level = match s.sound {
                Sound::Stem(part) => live::level(&loaded.song, part),
                Sound::Backing => live::backing_level(&loaded.song),
            } + f64::from(s.volume);
            score.voices.push(Voice {
                sound: r.sound.clone(),
                from: PAD + ((s.first - r.first) as f64 * song_beat).round() as usize,
                at,
                frames: frames(s.at + s.len) - at,
                gain: 10f64.powf(level / 20.0) as f32,
                fade_in: frames(s.fade_in.into()),
                fade_out: frames(s.fade_out.into()),
            });
        }
        // Keep old sound for undoing, up to about 1.5 GB of it.
        let size: usize = self.ready.values().flatten().map(|r| r.sound.len() * 4).sum();
        if size > 1_500_000_000 {
            self.ready.values_mut().for_each(|all| all.retain(|r| used.contains(&Arc::as_ptr(&r.sound))));
        }
        (score, missing)
    }
}

fn render(job: Job) -> Done {
    let Job { key, first, beats, loaded } = job;
    let song = &loaded.song;
    let (source, part) = match key.sound {
        Sound::Stem(part) => (song.stem(part.stem()), part),
        Sound::Backing => (song.backing(&loaded.original), Part::Other),
    };
    let sound = source.map(|source| live::stretch(song, part, first, beats, &source, f64::from_bits(key.tempo), f64::from_bits(key.shift)));
    let (sound, failed) = match sound {
        Ok(sound) => (sound, None),
        // Silence, so it isn't tried over and over.
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    Done { key, ready: Ready { first, beats, sound: Arc::new(sound) }, failed }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmoved_cuts_are_joined() {
        let span = |first, at: usize, len: usize| Span { media: 1, sound: Sound::Stem(Part::Bass), first, beats: len, at: at as f64, len: len as f64, tempo: 100.0, volume: 0.0, fade_in: 0.0, fade_out: 0.0, shift: 0.0 };
        assert_eq!(join(vec![span(14, 4, 6), span(10, 0, 4)]), [span(10, 0, 10)]);
        // Moved, from elsewhere in the song, or a different volume.
        assert_eq!(join(vec![span(10, 0, 4), span(14, 5, 6)]).len(), 2);
        assert_eq!(join(vec![span(10, 0, 4), span(15, 4, 6)]).len(), 2);
        assert_eq!(join(vec![span(10, 0, 4), Span { volume: 1.0, ..span(14, 4, 6) }]).len(), 2);
    }
}
