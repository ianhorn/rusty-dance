//! Piecemeal mixes: chosen stretches of songs, played one after another.

use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::{
    grid,
    plan::{Clip, Part},
    song::Song,
};

/// A song, or part of one, as typed: `song.mp3` or `song.mp3@0:30-1:15`.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub path: PathBuf,
    pub from: Option<f64>,
    pub to: Option<f64>,
}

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
    let whole = Request { path: text.into(), from: None, to: None };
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
    Ok(Request { path: path.into(), from, to })
}

pub struct Piece {
    pub song: usize,
    pub at_bar: usize,
    pub bars: usize,
    /// What will really play, in seconds of the original song.
    pub from: f64,
    pub to: f64,
}

/// `wanted` lists (song, from, to). Each piece moves to the nearest bar lines,
/// so the beat never stumbles at a join.
pub fn plan(
    songs: &[Song],
    wanted: &[(usize, Option<f64>, Option<f64>)],
    bpm: f64,
) -> Result<(Vec<Piece>, Vec<Clip>)> {
    let (mut pieces, mut clips, mut at_bar) = (Vec::new(), Vec::new(), 0);
    for &(song, from, to) in wanted {
        let s = &songs[song];
        let per_bar = grid::beats_per_bar(s.bpm, bpm);
        let beats = &s.beats.beats;
        let starts = grid::settled_bar_starts(&grid::bar_starts(beats, &s.beats.downbeats));
        let from = from.unwrap_or(0.0);
        let first = (0..beats.len())
            .filter(|i| starts[*i])
            .min_by(|a, b| (beats[*a] - from).abs().total_cmp(&(beats[*b] - from).abs()));
        let Some(first) = first else { bail!("couldn't find the bars in {}", s.name) };
        let to = to.unwrap_or(s.beats.duration);
        let wanted = beats[first..].iter().filter(|b| **b < to - 0.1).count();
        let room = (beats.len() - 1 - first) / per_bar;
        let bars = ((wanted as f64 / per_bar as f64).round() as usize).min(room);
        if bars == 0 {
            bail!("that part of {} is shorter than one bar", s.name);
        }
        for part in [Part::Drums, Part::Bass, Part::Other] {
            let mut clip = Clip::new(song, part, first, at_bar, bars);
            clip.natural = true;
            clip.overlap_beats = if part == Part::Other { 2.0 } else { 0.0 };
            clips.push(clip);
        }
        pieces.push(Piece {
            song,
            at_bar,
            bars,
            from: beats[first],
            to: beats[first + bars * per_bar],
        });
        at_bar += bars;
    }
    Ok((pieces, clips))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_requests() {
        let r = parse_request(r"C:\music\a - b.mp3@0:30-1:15").unwrap();
        assert_eq!(r, Request { path: r"C:\music\a - b.mp3".into(), from: Some(30.0), to: Some(75.0) });
        assert_eq!(parse_request("a.mp3@1:00-").unwrap().to, None);
        assert_eq!(parse_request("me@home.mp3").unwrap().path, PathBuf::from("me@home.mp3"));
        assert_eq!(parse_request("a.mp3").unwrap().from, None);
        assert!(parse_request("a.mp3@1:00-0:30").is_err());
        assert!(parse_request("a.mp3@x-0:30").is_err());
    }
}
