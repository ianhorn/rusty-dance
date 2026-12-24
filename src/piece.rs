//! Piecemeal mixes: chosen stretches of songs, played one after another.

use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::{
    grid,
    plan::{Clip, Part},
    song::Song,
};

/// A song, or part of one, as typed: `song.mp3` or `song.mp3@0:30-1:15`. With
/// `+` in front it plays at the same time as the one before.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub path: PathBuf,
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub together: bool,
}

/// A stretch of a song to play.
#[derive(Clone, Debug)]
pub struct Wanted {
    pub song: usize,
    /// In seconds; `None` is the song's start or end.
    pub from: Option<f64>,
    pub to: Option<f64>,
    /// Which of its pieces to play. Any the song doesn't have are left out.
    pub parts: Vec<Part>,
    /// Start along with the stretch before, instead of after it.
    pub together: bool,
}

/// Everything but the voice.
pub const MUSIC: [Part; 3] = [Part::Drums, Part::Bass, Part::Other];

/// "1:18" or "78" to seconds.
pub fn parse_time(text: &str) -> Result<f64, String> {
    let bad = || format!("\"{text}\" isn't a time like 1:18");
    let (minutes, seconds) = text.split_once(':').unwrap_or(("0", text));
    let minutes: u32 = minutes.parse().map_err(|_| bad())?;
    let seconds: f64 = seconds.parse().map_err(|_| bad())?;
    if !(0.0..600.0).contains(&seconds) {
        return Err(bad());
    }
    Ok(minutes as f64 * 60.0 + seconds)
}

pub fn parse_request(text: &str) -> Result<Request, String> {
    let (together, text) = text.strip_prefix('+').map_or((false, text), |rest| (true, rest));
    let whole = Request { path: text.into(), from: None, to: None, together };
    // A song's own name may contain "@", so only split where times follow.
    let Some((path, times)) = text.rsplit_once('@') else { return Ok(whole) };
    let Some((from, to)) = times.split_once('-') else { return Ok(whole) };
    let time = |t: &str| if t.is_empty() { Ok(None) } else { parse_time(t).map(Some) };
    let (from, to) = (time(from)?, time(to)?);
    if let (Some(from), Some(to)) = (from, to)
        && to <= from
    {
        return Err(format!("\"{times}\" ends before it starts"));
    }
    Ok(Request { path: path.into(), from, to, together })
}

pub struct Piece {
    pub song: usize,
    pub parts: Vec<Part>,
    pub at_bar: usize,
    pub bars: usize,
    /// What will really play, in seconds of the original song.
    pub from: f64,
    pub to: f64,
}

/// The beats that start a bar, by index.
pub fn bar_lines(song: &Song) -> Vec<usize> {
    let starts = grid::bar_starts(&song.beats.beats, &song.beats.downbeats);
    let settled = grid::settled_bar_starts(&starts);
    (0..settled.len()).filter(|i| settled[*i]).collect()
}

/// The stretch from the bar line nearest `from` to about `to`, in seconds: its
/// first beat, and how many beats. `None` if that's less than a bar.
pub fn fit(song: &Song, lines: &[usize], from: f64, to: f64, per_bar: usize) -> Option<(usize, usize)> {
    let beats = &song.beats.beats;
    let first = lines.iter().copied().min_by(|a, b| (beats[*a] - from).abs().total_cmp(&(beats[*b] - from).abs()))?;
    let wanted = beats[first..].iter().filter(|b| **b < to - 0.1).count();
    let bars = ((wanted as f64 / per_bar as f64).round() as usize).min((beats.len() - 1 - first) / per_bar);
    (bars > 0).then_some((first, bars * per_bar))
}

/// Each piece starts and ends on bar lines, so the beat never stumbles at a
/// join. After pieces that play together, the next waits for the longest.
pub fn plan(
    songs: &[Song],
    wanted: &[Wanted],
    bpm: f64,
) -> Result<(Vec<Piece>, Vec<Clip>)> {
    let (mut pieces, mut clips) = (Vec::new(), Vec::new());
    let (mut at_bar, mut end) = (0, 0);
    for &Wanted { song, from, to, ref parts, together } in wanted {
        let s = &songs[song];
        let parts: Vec<Part> = parts.iter().copied().filter(|p| s.has(p.stem())).collect();
        if parts.is_empty() {
            bail!("choose drums, bass or other for {}", s.name);
        }
        if !together {
            at_bar = end;
        }
        let per_bar = grid::beats_per_bar(s.bpm, bpm);
        let beats = &s.beats.beats;
        let lines = bar_lines(s);
        if lines.is_empty() {
            bail!("couldn't find the bars in {}", s.name);
        }
        let to = to.unwrap_or(s.beats.duration);
        let Some((first, count)) = fit(s, &lines, from.unwrap_or(0.0), to, per_bar) else {
            bail!("that part of {} is shorter than one bar", s.name);
        };
        let bars = count / per_bar;
        for &part in &parts {
            let mut clip = Clip::new(song, part, first, at_bar, bars);
            clip.natural = true;
            clip.overlap_beats = if part == Part::Other { 2.0 } else { 0.0 };
            add_clip(&mut clips, clip, per_bar);
        }
        pieces.push(Piece {
            song,
            parts,
            at_bar,
            bars,
            from: beats[first],
            to: beats[first + bars * per_bar],
        });
        end = end.max(at_bar + bars);
    }
    Ok((pieces, clips))
}

/// Adds a clip. If it carries straight on from another, as when a part was cut
/// but not moved, they become one: a crossfade there would be heard.
fn add_clip(clips: &mut Vec<Clip>, clip: Clip, per_bar: usize) {
    let before = clips.iter_mut().find(|c| {
        c.song == clip.song
            && c.part == clip.part
            && c.at_bar + c.bars == clip.at_bar
            && c.from_beat + c.bars * per_bar == clip.from_beat
    });
    match before {
        Some(c) => c.bars += clip.bars,
        None => clips.push(clip),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_requests() {
        let r = parse_request(r"C:\music\a - b.mp3@0:30-1:15").unwrap();
        assert_eq!(r, Request { path: r"C:\music\a - b.mp3".into(), from: Some(30.0), to: Some(75.0), together: false });
        let r = parse_request("+a.mp3@0:30-").unwrap();
        assert_eq!((r.path, r.from, r.together), (PathBuf::from("a.mp3"), Some(30.0), true));
        assert_eq!(parse_request("a.mp3@1:00-").unwrap().to, None);
        assert_eq!(parse_request("me@home.mp3").unwrap().path, PathBuf::from("me@home.mp3"));
        assert_eq!(parse_request("a.mp3").unwrap().from, None);
        assert!(parse_request("a.mp3@1:00-0:30").is_err());
        assert!(parse_request("a.mp3@x-0:30").is_err());
    }

    #[test]
    fn an_unmoved_cut_is_not_heard() {
        let mut clips = Vec::new();
        add_clip(&mut clips, Clip::new(0, Part::Other, 8, 2, 4), 4);
        add_clip(&mut clips, Clip::new(0, Part::Other, 24, 6, 3), 4);
        assert_eq!(clips, [Clip::new(0, Part::Other, 8, 2, 7)]);
        // Moved, from elsewhere in the song, or another piece: all separate.
        add_clip(&mut clips, Clip::new(0, Part::Other, 36, 10, 1), 4);
        add_clip(&mut clips, Clip::new(0, Part::Other, 40, 9, 1), 4);
        add_clip(&mut clips, Clip::new(0, Part::Bass, 36, 9, 1), 4);
        assert_eq!(clips.len(), 4);
    }
}
