//! Beat grids: tidying detected beats and finding their tempo and bars.

/// Beats are detected in 20 ms steps. Fit a line through each beat's
/// neighbours to remove that jitter while still following real tempo drift.
pub fn smooth(beats: &[f64]) -> Vec<f64> {
    const REACH: usize = 4;
    (0..beats.len())
        .map(|i| {
            // Same reach on both sides, so the ends aren't pulled one way.
            let reach = REACH.min(i).min(beats.len() - 1 - i);
            let near = &beats[i - reach..=i + reach];
            near.iter().sum::<f64>() / near.len() as f64
        })
        .collect()
}

pub fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

/// Typical tempo, measured over 8-beat spans so detection steps don't matter.
pub fn bpm(beats: &[f64]) -> f64 {
    let spans = beats.windows(9).map(|w| 60.0 * 8.0 / (w[8] - w[0])).collect();
    median(spans)
}

/// How far a song should be sped up to reach `target`, treating double and
/// half time as the same tempo. Always between 0.75 and 1.5: speeding up
/// sounds better than slowing down.
pub fn speed(song_bpm: f64, target: f64) -> f64 {
    let ratio = target / song_bpm;
    ratio / 2f64.powf((ratio / 1.5).log2().ceil())
}

/// How many of a song's beats fit in one 4-beat bar of the mix: normally 4,
/// but 8 or 2 when it plays at double or half time.
pub fn beats_per_bar(song_bpm: f64, target: f64) -> usize {
    (4.0 * speed(song_bpm, target) * song_bpm / target).round().max(1.0) as usize
}

/// Whether each beat starts a bar, according to the beat detector.
pub fn bar_starts(beats: &[f64], downbeats: &[f64]) -> Vec<bool> {
    beats.iter().map(|b| downbeats.iter().any(|d| (d - b).abs() < 0.03)).collect()
}

/// Like `bar_starts`, but each beat goes by what most bars around it do. A few
/// misheard bar lines, common in intros, then don't matter.
pub fn settled_bar_starts(starts: &[bool]) -> Vec<bool> {
    const REACH: usize = 32;
    (0..starts.len())
        .map(|i| {
            let mut votes = [0; 4];
            let near = i.saturating_sub(REACH)..(i + REACH).min(starts.len());
            near.filter(|j| starts[*j]).for_each(|j| votes[j % 4] += 1);
            votes[i % 4] > 0 && votes.iter().all(|v| *v <= votes[i % 4])
        })
        .collect()
}

/// 0..=1: how well a run of beats fits steady 4-beat bars starting at its
/// first beat, at a steady tempo.
pub fn regularity(beats: &[f64], starts: &[bool]) -> f64 {
    let on = starts.iter().step_by(4).filter(|s| **s).count() as f64;
    let bars = starts.len().div_ceil(4) as f64;
    let gaps: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    let typical = median(gaps.clone());
    let steady = gaps.iter().filter(|g| (*g / typical - 1.0).abs() < 0.12).count() as f64;
    (on / bars) * (steady / gaps.len().max(1) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoothing_removes_steps() {
        let beats: Vec<f64> = (0..64).map(|i| (i as f64 * 0.652 / 0.02).round() * 0.02).collect();
        for (i, b) in smooth(&beats).iter().enumerate().skip(4).take(56) {
            assert!((b - i as f64 * 0.652).abs() < 0.006, "beat {i} off");
        }
        assert!((bpm(&beats) - 60.0 / 0.652).abs() < 0.5);
    }

    #[test]
    fn misheard_bars_are_outvoted() {
        // Bars really start on beats 1, 5, 9... but the first two were misheard.
        let heard: Vec<bool> = (0..80).map(|i| if i < 8 { i % 4 == 0 } else { i % 4 == 1 }).collect();
        let settled = settled_bar_starts(&heard);
        assert!(settled.iter().enumerate().all(|(i, s)| *s == (i % 4 == 1)));
    }

    #[test]
    fn speed_folds_octaves() {
        assert!((speed(66.0, 92.0) - 1.394).abs() < 0.01);
        assert!((speed(66.1, 94.3) - 1.427).abs() < 0.01);
        assert!((speed(120.0, 66.0) - 1.1).abs() < 0.01);
        assert!((speed(100.0, 100.0) - 1.0).abs() < 1e-9);
        assert_eq!(beats_per_bar(66.0, 92.0), 4);
        assert_eq!(beats_per_bar(130.0, 66.0), 8);
        assert_eq!(beats_per_bar(66.0, 130.0), 2);
    }
}
