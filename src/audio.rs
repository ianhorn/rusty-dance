//! Reading songs and reading/writing WAV files.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

use anyhow::{Context, Result, bail};
use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    errors::Error,
    formats::{TrackType, probe::Hint},
    io::MediaSourceStream,
};

/// Every stem and every mix uses this rate.
pub const RATE: u32 = 44_100;

/// Interleaved samples.
pub struct Audio {
    pub samples: Vec<f32>,
    pub channels: u16,
    pub rate: u32,
}

/// Decode any supported music file (MP3, M4A, FLAC, OGG, WAV...).
pub fn decode(path: &Path) -> Result<Audio> {
    let file = File::open(path).with_context(|| format!("can't open {}", path.display()))?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, Default::default(), Default::default())
        .with_context(|| format!("{} isn't a music file I can read", path.display()))?;
    let track = format.default_track(TrackType::Audio).context("no audio track")?;
    let track_id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).context("unknown codec")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())?;

    let mut out = Audio { samples: Vec::new(), channels: 0, rate: 0 };
    let mut packet_samples: Vec<f32> = Vec::new();
    while let Some(packet) = format.next_packet()? {
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(Error::DecodeError(_)) => continue, // skip a damaged packet
            Err(e) => return Err(e.into()),
        };
        out.rate = buf.spec().rate();
        out.channels = buf.spec().channels().count() as u16;
        packet_samples.resize(buf.samples_interleaved(), 0.0);
        buf.copy_to_slice_interleaved(&mut packet_samples);
        out.samples.extend_from_slice(&packet_samples);
    }
    if out.samples.is_empty() {
        bail!("{} contains no audio", path.display());
    }
    Ok(out)
}

/// The same sound as stereo at [`RATE`], in step with what analyze.py splits.
pub fn to_stereo(audio: &Audio) -> Vec<f32> {
    let channels = audio.channels as usize;
    let stereo: Vec<f32> = audio.samples.chunks_exact(channels).flat_map(|f| [f[0], f[1.min(channels - 1)]]).collect();
    if audio.rate == RATE { stereo } else { resample(&stereo, audio.rate) }
}

/// Stereo from another rate to [`RATE`], by windowed sinc, with no delay.
fn resample(from: &[f32], rate: u32) -> Vec<f32> {
    const REACH: f64 = 48.0; // zero crossings on each side
    let gcd = |mut a: usize, mut b: usize| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let common = gcd(rate as usize, RATE as usize);
    // Output frame `i` falls at input frame `i * step / phases`.
    let (step, phases) = (rate as usize / common, RATE as usize / common);
    let cutoff = (RATE as f64 / rate as f64).min(1.0) * 0.97;
    let half = (REACH / cutoff).ceil() as usize;
    let taps: Vec<Vec<f32>> = (0..phases)
        .map(|phase| {
            let taps = (0..2 * half).map(|k| {
                let x = k as f64 - (half - 1) as f64 - phase as f64 / phases as f64;
                let y = std::f64::consts::PI * x * cutoff;
                let sinc = if y.abs() < 1e-9 { 1.0 } else { y.sin() / y };
                // Blackman window.
                let w = std::f64::consts::PI * x / half as f64;
                sinc * (0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos())
            });
            let taps: Vec<f64> = taps.collect();
            let sum: f64 = taps.iter().sum();
            taps.iter().map(|t| (t / sum) as f32).collect()
        })
        .collect();
    let frames = from.len() / 2;
    let count = (frames as f64 * phases as f64 / step as f64).round() as usize;
    let mut out = Vec::with_capacity(count * 2);
    for i in 0..count {
        let (at, phase) = (i * step / phases, i * step % phases);
        let mut sum = [0.0f32; 2];
        for (k, tap) in taps[phase].iter().enumerate() {
            let Some(frame) = (at + k + 1).checked_sub(half).filter(|f| *f < frames) else { continue };
            sum[0] += tap * from[frame * 2];
            sum[1] += tap * from[frame * 2 + 1];
        }
        out.extend(sum);
    }
    out
}

pub fn write_wav(path: &Path, audio: &Audio) -> Result<()> {
    let spec = hound::WavSpec {
        channels: audio.channels,
        sample_rate: audio.rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)
        .with_context(|| format!("can't write {}", path.display()))?;
    for &s in &audio.samples {
        writer.write_sample(s)?;
    }
    Ok(writer.finalize()?)
}

/// Save as MP3 or WAV, depending on the file name.
pub fn save(path: &Path, audio: &Audio) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("wav") => write_wav(path, audio),
        Some("mp3") => write_mp3(path, audio),
        _ => bail!("{} should end in .mp3 or .wav", path.display()),
    }
}

/// 320 kbps stereo.
fn write_mp3(path: &Path, audio: &Audio) -> Result<()> {
    use mp3lame_encoder::{Bitrate, Builder, FlushNoGap, InterleavedPcm, Quality};
    let fail = |e| anyhow::anyhow!("MP3 encoder: {e}");
    let mut encoder = Builder::new()
        .context("can't start the MP3 encoder")?
        .with_num_channels(2)
        .and_then(|b| b.with_sample_rate(audio.rate))
        .and_then(|b| b.with_brate(Bitrate::Kbps320))
        .and_then(|b| b.with_quality(Quality::Best))
        // This header would need patching in afterwards; it's only for VBR.
        .and_then(|b| b.with_to_write_vbr_tag(false))
        .and_then(|b| b.build())
        .map_err(|e| anyhow::anyhow!("MP3 encoder: {e}"))?;
    let room = mp3lame_encoder::max_required_buffer_size(audio.samples.len() / 2) + 7200;
    let mut out = Vec::with_capacity(room);
    encoder.encode_to_vec(InterleavedPcm(&audio.samples), &mut out).map_err(fail)?;
    encoder.flush_to_vec::<FlushNoGap>(&mut out).map_err(fail)?;
    std::fs::write(path, out).with_context(|| format!("can't write {}", path.display()))
}

/// Our own chunk in a WAV file. Players skip chunks they don't know.
const NOTE: &[u8; 4] = b"rmix";

/// Copy a WAV file, with a note for this program tucked in after the sound.
pub fn copy_with_note(from: &Path, to: &Path, note: &str) -> Result<()> {
    let copy = || -> std::io::Result<()> {
        fs::copy(from, to)?;
        let mut file = OpenOptions::new().write(true).open(to)?;
        let end = file.seek(SeekFrom::End(0))?;
        let mut chunk = vec![0; (end % 2) as usize]; // chunks start on even bytes
        chunk.extend(NOTE);
        chunk.extend((note.len() as u32).to_le_bytes());
        chunk.extend(note.as_bytes());
        chunk.resize(chunk.len() + note.len() % 2, 0);
        file.write_all(&chunk)?;
        let size = u32::try_from(end + chunk.len() as u64 - 8).map_err(std::io::Error::other)?;
        file.seek(SeekFrom::Start(4))?;
        file.write_all(&size.to_le_bytes())
    };
    copy().with_context(|| format!("can't write {}", to.display()))
}

/// The note left by [`copy_with_note`], if this is a WAV file with one.
pub fn read_note(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut head = [0; 12];
    file.read_exact(&mut head).ok()?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return None;
    }
    loop {
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk).ok()?;
        let size = u32::from_le_bytes(chunk[4..].try_into().ok()?);
        if &chunk[..4] == NOTE {
            let mut note = Vec::new();
            file.take(size.into()).read_to_end(&mut note).ok()?;
            return String::from_utf8(note).ok();
        }
        file.seek_relative(i64::from(size) + i64::from(size % 2)).ok()?;
    }
}

/// Read a 32-bit float stereo WAV, as written by analyze.py.
pub fn read_stem(path: &Path) -> Result<Vec<f32>> {
    let reader = hound::WavReader::open(path)
        .with_context(|| format!("can't read {}", path.display()))?;
    let spec = reader.spec();
    if spec.channels != 2 || spec.sample_rate != RATE {
        bail!("{} should be 44.1 kHz stereo", path.display());
    }
    Ok(reader.into_samples::<f32>().collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_the_tune_and_the_timing() {
        let tone = |rate: u32| -> Vec<f32> {
            let at = |i: u32| (i as f32 / rate as f32 * 3000.0 * std::f32::consts::TAU).sin() * 0.5;
            (0..rate / 2).flat_map(|i| [at(i), -at(i)]).collect()
        };
        for rate in [48_000, 32_000, 96_000] {
            let out = to_stereo(&Audio { samples: tone(rate), channels: 2, rate });
            let want = tone(RATE);
            assert_eq!(out.len(), want.len());
            let middle = 4000..want.len() - 4000;
            let worst = out[middle.clone()].iter().zip(&want[middle]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 0.002, "{rate}: off by {worst}");
        }
        let mono = to_stereo(&Audio { samples: vec![0.1, 0.2], channels: 1, rate: RATE });
        assert_eq!(mono, [0.1, 0.1, 0.2, 0.2]);
    }

    #[test]
    fn notes_survive_and_leave_the_sound_alone() {
        let dir = std::env::temp_dir().join(format!("rusty-mixer-note-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (plain, noted) = (dir.join("plain.wav"), dir.join("noted.wav"));
        let samples: Vec<f32> = (0..2000).map(|i| (i as f32 * 0.1).sin()).collect();
        write_wav(&plain, &Audio { samples: samples.clone(), channels: 2, rate: RATE }).unwrap();
        copy_with_note(&plain, &noted, "odd").unwrap();
        assert_eq!(read_note(&noted).as_deref(), Some("odd"));
        assert_eq!(read_note(&plain), None);
        assert_eq!(read_stem(&noted).unwrap(), samples);
        assert_eq!(decode(&noted).unwrap().samples, samples);
        fs::remove_dir_all(dir).unwrap();
    }
}
