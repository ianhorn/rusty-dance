//! Reading songs and reading/writing WAV files.

use std::{fs::File, path::Path};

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
