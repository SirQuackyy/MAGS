//! Lightweight peak envelopes for silent timeline previews. A bounded caller-
//! supplied WAV replaces decoding an entire clip to floating-point samples.
use anyhow::{ensure, Result};
use hound::{SampleFormat, WavReader};

pub struct Peaks {
    pub duration: f64,
    pub sample_rate: u32,
    pub envelope: Vec<f32>,
}

/// Return per-frame absolute peaks across all channels on one fixed 0..1 scale.
/// Anti-phase stereo must not become a silent waveform in the timeline.
pub fn pcm16(bytes: &[u8], columns: usize) -> Result<Peaks> {
    ensure!((1..=4096).contains(&columns), "Invalid envelope size");
    let mut reader = WavReader::new(bytes)?;
    let spec = reader.spec();
    let frames = reader.duration() as usize;
    ensure!(
        spec.sample_format == SampleFormat::Int
            && spec.bits_per_sample == 16
            && (1..=8).contains(&spec.channels)
            && spec.sample_rate != 0
            && frames > 0
            && reader.len() as usize <= bytes.len() / 2,
        "Expected nonempty PCM16 WAV"
    );
    let count = columns.min(frames);
    let mut envelope = vec![0f32; count];
    for (i, sample) in reader.samples::<i16>().enumerate() {
        let frame = i / usize::from(spec.channels);
        let bucket = (frame as u64 * count as u64 / frames as u64) as usize;
        envelope[bucket] = envelope[bucket].max(f32::from(sample?.unsigned_abs()) / 32768.);
    }
    Ok(Peaks {
        duration: frames as f64 / f64::from(spec.sample_rate),
        sample_rate: spec.sample_rate,
        envelope,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn envelope_keeps_stereo_peaks_and_sample_time_and_rejects_truncation() {
        let mut data = std::io::Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(&mut data, spec).unwrap();
        for sample in [0i16, 0, 16384, -16384, i16::MIN, 0] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        let bytes = data.into_inner();
        let preview = pcm16(&bytes, 64).unwrap();
        assert_eq!(preview.envelope, [0., 0.5, 1.]);
        assert_eq!(preview.duration, 3. / 48000.);
        assert_eq!(pcm16(&bytes, 1).unwrap().envelope, [1.]);
        assert!(pcm16(&bytes[..bytes.len() - 1], 2).is_err());
        assert!(pcm16(&bytes, usize::MAX).is_err());
        assert!(pcm16(&[], 2).is_err());
    }
}
