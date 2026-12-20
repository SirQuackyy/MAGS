//! Audio analysis and mastering for the `audio_batch_master` tool.
//!
//! * Decoding: symphonia (wav / ogg-vorbis / flac / mp3).
//! * Loudness: EBU R128 / ITU-R BS.1770 integrated loudness and true peak via
//!   the `ebur128` crate.
//! * DSP (pure Rust): silence trim, gain normalisation with a true-peak
//!   ceiling (no limiter — gain is reduced instead and a warning is emitted),
//!   equal-power loop crossfade.
//! * Encoding: WAV via `hound`; OGG/Vorbis via `ffmpeg` (spawned hidden through
//!   `studio_proc`). If ffmpeg is unavailable the output falls back to WAV with
//!   a warning.

pub mod peaks;

use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use ebur128::{EbuR128, Mode};
use serde::{Deserialize, Serialize};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

/// Decoded, interleaved f32 PCM.
#[derive(Debug, Clone)]
pub struct PcmBuffer {
    pub sample_rate: u32,
    pub channels: u16,
    /// Interleaved samples in `[-1, 1]`.
    pub samples: Vec<f32>,
}

impl PcmBuffer {
    pub fn frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }

    pub fn duration_s(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames() as f64 / self.sample_rate as f64
        }
    }

    fn frame(&self, i: usize) -> &[f32] {
        let c = self.channels as usize;
        &self.samples[i * c..(i + 1) * c]
    }
}

/// Measured properties of an audio file / buffer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioStats {
    pub sample_rate: u32,
    pub channels: u16,
    pub duration_s: f64,
    /// Integrated loudness (LUFS). `None` for digital silence. Clips shorter
    /// than 1.2 s are measured by tiling them (the gating blocks need 400 ms).
    pub integrated_lufs: Option<f64>,
    /// Max true peak over channels (dBTP, 4x oversampled).
    pub true_peak_dbtp: Option<f64>,
    /// Max sample peak over channels (dBFS).
    pub sample_peak_dbfs: Option<f64>,
    /// Silence before the first sample above -60 dBFS.
    pub leading_silence_s: f64,
    /// Silence after the last sample above -60 dBFS.
    pub trailing_silence_s: f64,
    /// Size of the discontinuity when the clip wraps end→start, in dBFS
    /// (max over channels of |last − first|). Lower (more negative) = cleaner loop.
    pub loop_seam_db: Option<f64>,
}

/// What the clip is used for; selects default loudness targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum AudioKind {
    #[default]
    Sfx,
    Music,
    Ui,
    Ambience,
}

impl AudioKind {
    /// Default integrated loudness target: music/ambience −14 LUFS, SFX/UI −18 LUFS.
    pub fn default_target_lufs(self) -> f32 {
        match self {
            AudioKind::Music | AudioKind::Ambience => -14.0,
            AudioKind::Sfx | AudioKind::Ui => -18.0,
        }
    }

    fn is_long_form(self) -> bool {
        matches!(self, AudioKind::Music | AudioKind::Ambience)
    }

    /// Parse loose strings used by MCP callers ("sfx", "music", "ui", "ambience"/"amb").
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sfx" | "fx" | "sound" => Some(AudioKind::Sfx),
            "music" | "stem" | "bgm" => Some(AudioKind::Music),
            "ui" => Some(AudioKind::Ui),
            "ambience" | "ambient" | "amb" => Some(AudioKind::Ambience),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OutputFormat {
    /// `.wav` for short SFX/UI (< 10 s); `.ogg` for music/ambience or anything ≥ 10 s.
    #[default]
    Auto,
    Wav,
    Ogg,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterOptions {
    pub kind: AudioKind,
    /// Overrides [`AudioKind::default_target_lufs`].
    pub target_lufs: Option<f32>,
    /// True-peak ceiling, dBTP. Default −1.0.
    pub peak_ceiling_dbtp: f32,
    pub trim_silence: bool,
    /// Threshold for silence trimming, dBFS. Default −60.
    pub silence_threshold_dbfs: f32,
    /// Silence kept around the trimmed region, ms.
    pub pad_ms: u32,
    /// Build a seamless loop with an equal-power crossfade of the tail into the head.
    pub make_loop: bool,
    pub crossfade_ms: u32,
    pub output: OutputFormat,
    pub out_dir: PathBuf,
    /// Explicit ffmpeg path; otherwise resolved from PATH.
    pub ffmpeg: Option<PathBuf>,
}

impl MasterOptions {
    pub fn new(kind: AudioKind, out_dir: impl Into<PathBuf>) -> Self {
        Self {
            kind,
            target_lufs: None,
            peak_ceiling_dbtp: -1.0,
            trim_silence: true,
            silence_threshold_dbfs: -60.0,
            pad_ms: 10,
            make_loop: false,
            crossfade_ms: 250,
            output: OutputFormat::Auto,
            out_dir: out_dir.into(),
            ffmpeg: None,
        }
    }

    /// Settings shared by sfx_generate and its file-free Inspector preview.
    pub fn generated_wav(kind: AudioKind, out_dir: impl Into<PathBuf>) -> Self {
        let mut options = Self::new(kind, out_dir);
        options.output = OutputFormat::Wav;
        options.pad_ms = 5;
        options
    }

    pub fn target(&self) -> f32 {
        self.target_lufs.unwrap_or_else(|| self.kind.default_target_lufs())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterReport {
    pub input: PathBuf,
    pub output: PathBuf,
    pub kind: AudioKind,
    pub target_lufs: f32,
    pub before: AudioStats,
    pub after: AudioStats,
    pub gain_db: f64,
    pub trimmed_start_s: f64,
    pub trimmed_end_s: f64,
    pub loop_applied: bool,
    /// `"hound"` (WAV) or `"ffmpeg"` (OGG/Vorbis).
    pub encoder: String,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// Decode any supported file to interleaved f32.
pub fn decode(path: &Path) -> Result<PcmBuffer> {
    decode_with_limit(path, None, || true)
}

// Interactive review holds at most two decoded takes. Bound accumulation
// before extending the vector, including for compressed or malformed inputs.
pub(crate) fn decode_preview(path: &Path, active: impl Fn() -> bool) -> Result<PcmBuffer> {
    decode_with_limit(path, Some(24 * 1024 * 1024), active)
}

fn decode_with_limit(path: &Path, limit: Option<usize>, active: impl Fn() -> bool) -> Result<PcmBuffer> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    decode_source(path, Box::new(file), limit, active)
}

pub(crate) fn decode_preview_bytes(path: &Path, bytes: Vec<u8>, active: impl Fn() -> bool) -> Result<PcmBuffer> {
    decode_source(path, Box::new(std::io::Cursor::new(bytes)), Some(24 * 1024 * 1024), active)
}

fn decode_source(
    path: &Path, source: Box<dyn MediaSource>, limit: Option<usize>, active: impl Fn() -> bool,
) -> Result<PcmBuffer> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .with_context(|| format!("unsupported or corrupt audio file {}", path.display()))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("no audio track in {}", path.display()))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow!("track has no audio codec parameters"))?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .context("no decoder for codec")?;

    let mut out: Vec<f32> = Vec::new();
    let mut scratch: Vec<f32> = Vec::new();
    let mut rate = params.sample_rate.unwrap_or(0);
    let mut channels: u16 = params.channels.as_ref().map(|c| c.count() as u16).unwrap_or(0);

    loop {
        anyhow::ensure!(active(), "Audio selection changed");
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(anyhow!("read packet: {e}")),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                if let Some(limit) = limit {
                    anyhow::ensure!(buf.samples_interleaved() <= limit.saturating_sub(out.len()),
                        "Audio exceeds the 96 MiB decoded preview limit");
                    anyhow::ensure!(out.is_empty() || (rate == buf.spec().rate()
                        && usize::from(channels) == buf.spec().channels().count() as usize),
                        "Audio format changed during preview");
                }
                rate = buf.spec().rate();
                channels = buf.spec().channels().count() as u16;
                scratch.resize(buf.samples_interleaved(), 0.0);
                buf.copy_to_slice_interleaved(&mut scratch);
                out.extend_from_slice(&scratch);
            }
            Err(SymError::DecodeError(_)) if limit.is_none() => continue,
            Err(e) => return Err(anyhow!("decode: {e}")),
        }
    }
    if channels == 0 || rate == 0 {
        bail!("could not determine sample rate/channels for {}", path.display());
    }
    Ok(PcmBuffer { sample_rate: rate, channels, samples: out })
}

// ---------------------------------------------------------------------------
// Analysis
// ---------------------------------------------------------------------------

/// Decode and measure a file.
pub fn analyze(path: &Path) -> Result<AudioStats> {
    let pcm = decode(path)?;
    analyze_pcm(&pcm, -60.0)
}

fn lin_to_db(x: f64) -> Option<f64> {
    if x > 0.0 && x.is_finite() {
        Some(20.0 * x.log10())
    } else {
        None
    }
}

/// Measure an in-memory buffer. `silence_threshold_dbfs` is used for the
/// leading/trailing silence figures.
pub fn analyze_pcm(pcm: &PcmBuffer, silence_threshold_dbfs: f32) -> Result<AudioStats> {
    let ch = pcm.channels as usize;
    let frames = pcm.frames();
    let (lufs, tp, sp) = loudness(pcm)?;
    let thr = db_to_lin(silence_threshold_dbfs as f64) as f32;
    let (first, last) = active_range(pcm, thr);
    let (lead, trail) = match (first, last) {
        (Some(f), Some(l)) => (
            f as f64 / pcm.sample_rate as f64,
            (frames - 1 - l) as f64 / pcm.sample_rate as f64,
        ),
        _ => (pcm.duration_s(), pcm.duration_s()),
    };
    let seam = if frames >= 2 {
        let a = pcm.frame(frames - 1);
        let b = pcm.frame(0);
        let jump = (0..ch).map(|c| (a[c] - b[c]).abs()).fold(0.0f32, f32::max) as f64;
        Some(20.0 * jump.max(1e-6).log10())
    } else {
        None
    };
    Ok(AudioStats {
        sample_rate: pcm.sample_rate,
        channels: pcm.channels,
        duration_s: pcm.duration_s(),
        integrated_lufs: lufs,
        true_peak_dbtp: tp,
        sample_peak_dbfs: sp,
        leading_silence_s: lead,
        trailing_silence_s: trail,
        loop_seam_db: seam,
    })
}

/// (integrated LUFS, true peak dBTP, sample peak dBFS)
fn loudness(pcm: &PcmBuffer) -> Result<(Option<f64>, Option<f64>, Option<f64>)> {
    let ch = pcm.channels as u32;
    let mut meter = EbuR128::new(ch, pcm.sample_rate, Mode::I | Mode::TRUE_PEAK | Mode::SAMPLE_PEAK)
        .map_err(|e| anyhow!("ebur128 init: {e:?}"))?;
    // Short clips cannot fill a 400 ms gating block: tile them so the mean
    // square over the gated blocks equals the clip's own mean square.
    let min_frames = (pcm.sample_rate as f64 * 1.2) as usize;
    let frames = pcm.frames();
    if frames == 0 {
        return Ok((None, None, None));
    }
    if frames < min_frames {
        let reps = min_frames.div_ceil(frames);
        for _ in 0..reps {
            meter.add_frames_f32(&pcm.samples).map_err(|e| anyhow!("ebur128: {e:?}"))?;
        }
    } else {
        meter.add_frames_f32(&pcm.samples).map_err(|e| anyhow!("ebur128: {e:?}"))?;
    }
    let lufs = meter.loudness_global().ok().filter(|v| v.is_finite());
    let mut tp = 0.0f64;
    let mut sp = 0.0f64;
    for c in 0..ch {
        tp = tp.max(meter.true_peak(c).unwrap_or(0.0));
        sp = sp.max(meter.sample_peak(c).unwrap_or(0.0));
    }
    Ok((lufs, lin_to_db(tp), lin_to_db(sp)))
}

fn db_to_lin(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// First/last frame index whose absolute value exceeds `thr` on any channel.
fn active_range(pcm: &PcmBuffer, thr: f32) -> (Option<usize>, Option<usize>) {
    let ch = pcm.channels as usize;
    let loud = |i: usize| pcm.samples[i * ch..(i + 1) * ch].iter().any(|s| s.abs() > thr);
    let frames = pcm.frames();
    let first = (0..frames).find(|&i| loud(i));
    let last = (0..frames).rev().find(|&i| loud(i));
    (first, last)
}

/// Min/max envelope per bucket of the mono mix, for waveform drawing.
pub fn waveform(path: &Path, buckets: usize) -> Result<Vec<(f32, f32)>> {
    let pcm = decode(path)?;
    Ok(waveform_pcm(&pcm, buckets))
}

pub fn waveform_pcm(pcm: &PcmBuffer, buckets: usize) -> Vec<(f32, f32)> {
    let frames = pcm.frames();
    let buckets = buckets.max(1);
    let ch = pcm.channels.max(1) as usize;
    let mut out = Vec::with_capacity(buckets);
    for b in 0..buckets {
        let start = b * frames / buckets;
        let end = ((b + 1) * frames / buckets).max(start + 1).min(frames);
        let mut lo = 0.0f32;
        let mut hi = 0.0f32;
        let mut any = false;
        for i in start..end {
            let m = pcm.samples[i * ch..(i + 1) * ch].iter().sum::<f32>() / ch as f32;
            if !any {
                lo = m;
                hi = m;
                any = true;
            } else {
                lo = lo.min(m);
                hi = hi.max(m);
            }
        }
        out.push((lo, hi));
    }
    out
}

// ---------------------------------------------------------------------------
// DSP
// ---------------------------------------------------------------------------

/// Trim to the active range ± `pad_ms`. Returns seconds removed (start, end).
pub fn trim_silence(pcm: &mut PcmBuffer, threshold_dbfs: f32, pad_ms: u32) -> (f64, f64) {
    let frames = pcm.frames();
    if frames == 0 {
        return (0.0, 0.0);
    }
    let thr = db_to_lin(threshold_dbfs as f64) as f32;
    let (first, last) = active_range(pcm, thr);
    let (Some(first), Some(last)) = (first, last) else {
        return (0.0, 0.0); // all silence: leave untouched
    };
    let pad = (pad_ms as u64 * pcm.sample_rate as u64 / 1000) as usize;
    let start = first.saturating_sub(pad);
    let end = (last + 1 + pad).min(frames); // exclusive
    let ch = pcm.channels as usize;
    pcm.samples = pcm.samples[start * ch..end * ch].to_vec();
    let sr = pcm.sample_rate as f64;
    (start as f64 / sr, (frames - end) as f64 / sr)
}

/// Equal-power crossfade of the last `crossfade_ms` into the first
/// `crossfade_ms`; output is shorter by the crossfade length and loops
/// seamlessly (the old tail flows into the old head at the wrap point).
pub fn make_loop(pcm: &mut PcmBuffer, crossfade_ms: u32) -> Result<usize> {
    let frames = pcm.frames();
    let ch = pcm.channels as usize;
    let mut c = (crossfade_ms as u64 * pcm.sample_rate as u64 / 1000) as usize;
    c = c.min(frames / 2);
    if c < 2 {
        bail!("clip too short for a loop crossfade");
    }
    let n = frames - c;
    let mut out = Vec::with_capacity(n * ch);
    for i in 0..n {
        if i < c {
            let t = i as f32 / (c - 1) as f32;
            let fade_in = (t * std::f32::consts::FRAC_PI_2).sin();
            let fade_out = (t * std::f32::consts::FRAC_PI_2).cos();
            for k in 0..ch {
                let head = pcm.samples[i * ch + k];
                let tail = pcm.samples[(n + i) * ch + k];
                out.push(head * fade_in + tail * fade_out);
            }
        } else {
            out.extend_from_slice(&pcm.samples[i * ch..(i + 1) * ch]);
        }
    }
    pcm.samples = out;
    Ok(c)
}

pub fn apply_gain(pcm: &mut PcmBuffer, gain_db: f64) {
    let g = db_to_lin(gain_db) as f32;
    for s in &mut pcm.samples {
        *s *= g;
    }
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

// Reading metadata while another encoder replaces the same path can observe
// an unlinked inode on macOS. Serialize only destination inspection and
// publication. Writing the private siblings can still run in parallel.
static WAV_PUBLISH: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn wav_permissions(path: &Path) -> Result<Option<std::fs::Permissions>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.permissions().readonly() {
        bail!("Expected a writable regular WAV destination");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            bail!("Cannot replace a reparse point");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.nlink() != 1 {
            bail!("Cannot replace a multiply linked WAV");
        }
        // Preserve access bits without transferring special bits to new content.
        Ok(Some(std::fs::Permissions::from_mode(meta.mode() & 0o777)))
    }
    #[cfg(not(unix))]
    Ok(Some(meta.permissions()))
}

fn integer_pcm(sample: f32, max: f32) -> i32 {
    (sample.clamp(-1.0, 1.0) * max).round() as i32
}

/// Write integer PCM WAV with `bits` = 16 or 24.
pub fn write_wav(pcm: &PcmBuffer, path: &Path, bits: u16) -> Result<()> {
    let spec = hound::WavSpec {
        channels: pcm.channels,
        sample_rate: pcm.sample_rate,
        bits_per_sample: bits,
        sample_format: hound::SampleFormat::Int,
    };
    // Each encoder owns a new sibling. Never open an existing scratch pathname,
    // even when several jobs are finishing the same clip at once.
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let existing = {
        let _guard = WAV_PUBLISH.lock().map_err(|_| anyhow!("WAV publication interrupted"))?;
        wav_permissions(path)?
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix(".mags-wav-");
    #[cfg(unix)]
    if existing.is_none() {
        use std::os::unix::fs::PermissionsExt;
        // New WAVs retain File::create's usual creation mode, subject to umask.
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let mut pending = builder.tempfile_in(parent)?;
    {
        let writer = std::io::BufWriter::new(pending.as_file_mut());
        let mut w = hound::WavWriter::new(writer, spec)?;
        let max = ((1i64 << (bits - 1)) - 1) as f32;
        for &s in &pcm.samples {
            let v = integer_pcm(s, max);
            w.write_sample(v)?;
        }
        w.finalize()?;
    }
    let _guard = WAV_PUBLISH.lock().map_err(|_| anyhow!("WAV publication interrupted"))?;
    if let Some(permissions) = existing {
        if wav_permissions(path)?.as_ref() != Some(&permissions) {
            bail!("WAV destination changed while encoding");
        }
        pending.as_file().set_permissions(permissions)?;
        pending.persist(path)?;
    } else {
        pending.persist_noclobber(path)?;
    }
    Ok(())
}

fn encode_ogg(ffmpeg: &Path, pcm: &PcmBuffer, out: &Path) -> Result<()> {
    let tmp_wav = out.with_extension("ffmpeg-src.wav");
    write_wav(pcm, &tmp_wav, 24)?;
    let tmp_ogg = out.with_extension("tmp.ogg");
    let status = studio_proc::std_command(ffmpeg)
        .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(&tmp_wav)
        .args(["-c:a", "libvorbis", "-q:a", "6"])
        .arg(&tmp_ogg)
        .stdin(std::process::Stdio::null())
        .output();
    let _ = std::fs::remove_file(&tmp_wav);
    let output = status.with_context(|| format!("spawn {}", ffmpeg.display()))?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp_ogg);
        bail!("ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    std::fs::rename(&tmp_ogg, out)?;
    Ok(())
}

fn resolve_ffmpeg(opts: &MasterOptions) -> Option<PathBuf> {
    studio_proc::Tool::Ffmpeg.resolve(opts.ffmpeg.as_deref())
}

// ---------------------------------------------------------------------------
// Mastering
// ---------------------------------------------------------------------------

struct Adjustments {
    gain_db: f64,
    trimmed_start: f64,
    trimmed_end: f64,
    loop_applied: bool,
    warnings: Vec<String>,
}

fn prepare_master(pcm: &mut PcmBuffer, opts: &MasterOptions) -> Result<Adjustments> {
    let mut warnings = Vec::new();
    let (mut trimmed_start, mut trimmed_end) = (0.0, 0.0);
    if opts.trim_silence {
        (trimmed_start, trimmed_end) = trim_silence(pcm, opts.silence_threshold_dbfs, opts.pad_ms);
    }

    let mut loop_applied = false;
    if opts.make_loop {
        match make_loop(pcm, opts.crossfade_ms) {
            Ok(_) => loop_applied = true,
            Err(e) => warnings.push(format!("loop crossfade skipped: {e}")),
        }
    }

    let target = opts.target() as f64;
    let ceiling = opts.peak_ceiling_dbtp as f64;
    let (lufs, tp, _) = loudness(pcm)?;
    let mut gain_db = 0.0;
    match lufs {
        None => warnings.push("clip is digital silence; loudness normalisation skipped".into()),
        Some(l) => {
            gain_db = target - l;
            if let Some(tp) = tp {
                if tp + gain_db > ceiling {
                    let limited = ceiling - tp;
                    warnings.push(format!(
                        "target {target:.1} LUFS unreachable under the {ceiling:.1} dBTP ceiling without limiting; \
                         gain reduced from {gain_db:+.2} dB to {limited:+.2} dB (result ≈ {:.1} LUFS)",
                        l + limited
                    ));
                    gain_db = limited;
                }
            }
            apply_gain(pcm, gain_db);
        }
    }

    Ok(Adjustments { gain_db, trimmed_start, trimmed_end, loop_applied, warnings })
}

/// Match both 16-bit PCM boundaries of sfx_generate. The raw and mastered
/// files are normally written by hound and read back as signed PCM by Symphonia.
/// This path never creates a file, resolves ffmpeg or opens an audio device.
pub fn preview_generated_wav(mut pcm: PcmBuffer, kind: AudioKind) -> Result<(PcmBuffer, f64)> {
    anyhow::ensure!(
        matches!(kind, AudioKind::Ui | AudioKind::Sfx)
            && pcm.channels == 1
            && pcm.sample_rate == crate::sfx::SAMPLE_RATE
            && (441..=6 * pcm.sample_rate as usize).contains(&pcm.samples.len())
            && pcm.samples.iter().all(|s| s.is_finite()),
        "Expected one bounded synthesized effect"
    );
    fn wav16(pcm: &mut PcmBuffer) {
        for sample in &mut pcm.samples {
            *sample = integer_pcm(*sample, i16::MAX as f32) as f32 / 32768.;
        }
    }
    wav16(&mut pcm);
    let opts = MasterOptions::generated_wav(kind, PathBuf::new());
    let change = prepare_master(&mut pcm, &opts)?;
    wav16(&mut pcm);
    Ok((pcm, change.gain_db))
}

/// Trim → loop → normalise → encode one file.
pub fn master(input: &Path, opts: &MasterOptions) -> Result<MasterReport> {
    let mut pcm = decode(input)?;
    let before = analyze_pcm(&pcm, opts.silence_threshold_dbfs)?;
    let target = opts.target() as f64;
    let ceiling = opts.peak_ceiling_dbtp as f64;
    let Adjustments { gain_db, trimmed_start, trimmed_end, loop_applied, mut warnings } =
        prepare_master(&mut pcm, opts)?;

    let long = pcm.duration_s() >= 10.0;
    let want_ogg = match opts.output {
        OutputFormat::Ogg => true,
        OutputFormat::Wav => false,
        OutputFormat::Auto => opts.kind.is_long_form() || long,
    };
    std::fs::create_dir_all(&opts.out_dir).with_context(|| format!("create {}", opts.out_dir.display()))?;
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("audio");
    let bits = if opts.kind.is_long_form() { 24 } else { 16 };

    let (output, encoder) = if want_ogg {
        let out = opts.out_dir.join(format!("{stem}.ogg"));
        match resolve_ffmpeg(opts) {
            Some(ff) => match encode_ogg(&ff, &pcm, &out) {
                Ok(()) => (out, "ffmpeg"),
                Err(e) => {
                    warnings.push(format!("ogg encode failed ({e}); wrote .wav instead"));
                    let wav = opts.out_dir.join(format!("{stem}.wav"));
                    write_wav(&pcm, &wav, bits)?;
                    (wav, "hound")
                }
            },
            None => {
                warnings.push("ffmpeg not found on PATH; wrote .wav instead of .ogg".into());
                let wav = opts.out_dir.join(format!("{stem}.wav"));
                write_wav(&pcm, &wav, bits)?;
                (wav, "hound")
            }
        }
    } else {
        let wav = opts.out_dir.join(format!("{stem}.wav"));
        write_wav(&pcm, &wav, bits)?;
        (wav, "hound")
    };

    let after = analyze_pcm(&decode(&output)?, opts.silence_threshold_dbfs)?;
    if let Some(tp) = after.true_peak_dbtp {
        if tp > ceiling + 0.1 {
            warnings.push(format!("true peak {tp:.2} dBTP exceeds ceiling after encoding (codec overshoot)"));
        }
    }

    Ok(MasterReport {
        input: input.to_path_buf(),
        output,
        kind: opts.kind,
        target_lufs: target as f32,
        before,
        after,
        gain_db,
        trimmed_start_s: trimmed_start,
        trimmed_end_s: trimmed_end,
        loop_applied,
        encoder: encoder.to_string(),
        warnings,
    })
}

/// Master several files with the same options; failures are reported per file.
pub fn master_batch(inputs: &[PathBuf], opts: &MasterOptions) -> Vec<Result<MasterReport, String>> {
    inputs
        .iter()
        .map(|p| master(p, opts).map_err(|e| format!("{}: {e:#}", p.display())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, secs: f64, freq: f64, amp: f32, channels: u16) -> PcmBuffer {
        let n = (rate as f64 * secs) as usize;
        let mut s = Vec::with_capacity(n * channels as usize);
        for i in 0..n {
            let v = (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin() as f32 * amp;
            for _ in 0..channels {
                s.push(v);
            }
        }
        PcmBuffer { sample_rate: rate, channels, samples: s }
    }

    #[test]
    fn wav_failure_preserves_the_previous_take_and_unrelated_scratch_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("take.wav");
        let old_scratch = target.with_extension("wav.tmp");
        std::fs::write(&old_scratch, b"unrelated").unwrap();
        let mut pcm = sine(24_000, 0.1, 240., 0.6, 2);
        write_wav(&pcm, &target, 16).unwrap();
        let original = std::fs::read(&target).unwrap();
        pcm.samples.pop(); // hound rejects the unfinished stereo frame at finalize.
        assert!(write_wav(&pcm, &target, 24).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), original);
        assert_eq!(std::fs::read(&old_scratch).unwrap(), b"unrelated");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn wav_replacement_preserves_access_and_rejects_aliases() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("take.wav");
        let old_scratch = target.with_extension("wav.tmp");
        let other = dir.path().join("unrelated");
        std::fs::write(&other, b"keep").unwrap();
        symlink(&other, &old_scratch).unwrap();
        let pcm = sine(24_000, 0.1, 100., 0.2, 1);
        write_wav(&pcm, &target, 16).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_wav(&pcm, &target, 24).unwrap();
        assert_eq!(target.metadata().unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(std::fs::read_link(&old_scratch).unwrap(), other);
        assert!(write_wav(&pcm, &old_scratch, 16).is_err());
        let alias = dir.path().join("alias.wav");
        std::fs::hard_link(&other, &alias).unwrap();
        assert!(write_wav(&pcm, &alias, 16).is_err());
        assert_eq!(std::fs::read(&other).unwrap(), b"keep");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o440)).unwrap();
        assert!(write_wav(&pcm, &target, 16).is_err());
        assert_eq!(hound::WavReader::open(target).unwrap().spec().bits_per_sample, 24);
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_wav_publications_never_mix_two_encoders_samples() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.wav");
        std::fs::write(&path, b"prior").unwrap();
        let gate = std::sync::Barrier::new(3);
        std::thread::scope(|scope| {
            for level in [0.25, 0.5, 0.75] {
                let (target, start) = (&path, &gate);
                scope.spawn(move || {
                    let pcm = PcmBuffer { sample_rate: 24_000, channels: 1, samples: vec![level; 24_000] };
                    start.wait();
                    for _ in 0..12 {
                        write_wav(&pcm, target, 16).unwrap();
                    }
                });
            }
        });
        let mut reader = hound::WavReader::open(path).unwrap();
        let samples: Vec<i16> = reader.samples().collect::<Result<_, _>>().unwrap();
        assert_eq!(samples.len(), 24_000);
        assert!([8192, 16384, 24575].contains(&samples[0]));
        assert!(samples.iter().all(|v| *v == samples[0]));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    fn write_f32_wav(pcm: &PcmBuffer, path: &Path) {
        let spec = hound::WavSpec {
            channels: pcm.channels,
            sample_rate: pcm.sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for &s in &pcm.samples {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn analyze_sine_matches_bs1770_reference() {
        // BS.1770: a 0 dBFS 1 kHz sine in one channel reads −3.01 LUFS, so
        // amplitude 0.5 (−6.02 dB) reads ≈ −9.03 LUFS.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sine.wav");
        write_f32_wav(&sine(48_000, 3.0, 997.0, 0.5, 1), &p);
        let st = analyze(&p).unwrap();
        let l = st.integrated_lufs.unwrap();
        assert!((l - (-9.03)).abs() < 0.5, "lufs {l}");
        let sp = st.sample_peak_dbfs.unwrap();
        assert!((sp - (-6.02)).abs() < 0.2, "peak {sp}");
        assert_eq!(st.channels, 1);
        assert!((st.duration_s - 3.0).abs() < 0.01);
    }

    #[test]
    fn short_clip_is_measured() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("blip.wav");
        write_f32_wav(&sine(48_000, 0.15, 997.0, 0.5, 1), &p);
        let l = analyze(&p).unwrap().integrated_lufs.unwrap();
        assert!((l - (-9.03)).abs() < 0.8, "lufs {l}");
    }

    #[test]
    fn master_hits_target_and_respects_ceiling() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("quiet.wav");
        write_f32_wav(&sine(44_100, 2.0, 440.0, 0.05, 2), &p);
        let mut o = MasterOptions::new(AudioKind::Sfx, dir.path().join("out"));
        o.trim_silence = false;
        let r = master(&p, &o).unwrap();
        let l = r.after.integrated_lufs.unwrap();
        assert!((l - (-18.0)).abs() < 0.5, "after {l}");
        assert!(r.after.true_peak_dbtp.unwrap() <= -1.0 + 0.05);
        assert_eq!(r.encoder, "hound");
        assert!(r.output.extension().unwrap() == "wav");

        // Unreachable target: a stereo sine at 0 LUFS peaks at ≈0 dBTP → gain is capped.
        let mut o2 = MasterOptions::new(AudioKind::Music, dir.path().join("out2"));
        o2.target_lufs = Some(0.0);
        o2.output = OutputFormat::Wav;
        let r2 = master(&p, &o2).unwrap();
        assert!(r2.after.true_peak_dbtp.unwrap() <= -1.0 + 0.1, "{:?}", r2.after);
        assert!(r2.warnings.iter().any(|w| w.contains("unreachable")));
    }

    #[test]
    fn trims_padded_silence() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("padded.wav");
        let rate = 48_000;
        let mut pcm = sine(rate, 1.0, 500.0, 0.3, 1);
        let pad = vec![0.0f32; rate as usize / 2];
        let mut s = pad.clone();
        s.extend_from_slice(&pcm.samples);
        s.extend_from_slice(&pad);
        pcm.samples = s;
        write_f32_wav(&pcm, &p);
        let st = analyze(&p).unwrap();
        assert!((st.leading_silence_s - 0.5).abs() < 0.01);
        let mut o = MasterOptions::new(AudioKind::Sfx, dir.path().join("o"));
        o.pad_ms = 0;
        let r = master(&p, &o).unwrap();
        assert!((r.trimmed_start_s - 0.5).abs() < 0.01, "{}", r.trimmed_start_s);
        assert!((r.trimmed_end_s - 0.5).abs() < 0.01, "{}", r.trimmed_end_s);
        assert!(r.after.leading_silence_s < 0.005);
        assert!((r.after.duration_s - 1.0).abs() < 0.01);
    }

    #[test]
    fn loop_crossfade_reduces_seam() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("loop.wav");
        // 2.37 cycles-off length → large wrap discontinuity.
        write_f32_wav(&sine(48_000, 2.0037, 220.0, 0.5, 1), &p);
        let before = analyze(&p).unwrap().loop_seam_db.unwrap();
        let mut o = MasterOptions::new(AudioKind::Ambience, dir.path().join("o"));
        o.make_loop = true;
        o.trim_silence = false;
        o.crossfade_ms = 200;
        let r = master(&p, &o).unwrap();
        assert!(r.loop_applied);
        let after = r.after.loop_seam_db.unwrap();
        assert!(after < before - 6.0, "before {before} after {after}");
        assert!((r.after.duration_s - (2.0037 - 0.2)).abs() < 0.01);
    }

    #[test]
    fn ogg_falls_back_without_ffmpeg() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("music.wav");
        write_f32_wav(&sine(48_000, 1.0, 330.0, 0.2, 2), &p);
        let mut o = MasterOptions::new(AudioKind::Music, dir.path().join("o"));
        o.ffmpeg = Some(dir.path().join("definitely-not-ffmpeg.exe"));
        let r = master(&p, &o).unwrap();
        // ffmpeg is absent on CI: we must still produce a mastered WAV.
        if r.encoder == "hound" {
            assert_eq!(r.output.extension().unwrap(), "wav");
            assert!(r.warnings.iter().any(|w| w.contains("ffmpeg")));
        } else {
            assert_eq!(r.output.extension().unwrap(), "ogg");
        }
        assert!((r.after.integrated_lufs.unwrap() - (-14.0)).abs() < 0.5);
    }

    #[test]
    fn waveform_buckets() {
        let pcm = sine(8_000, 1.0, 50.0, 0.8, 2);
        let w = waveform_pcm(&pcm, 100);
        assert_eq!(w.len(), 100);
        assert!(w.iter().all(|(lo, hi)| lo <= hi));
        let max = w.iter().map(|b| b.1).fold(0.0f32, f32::max);
        assert!((max - 0.8).abs() < 0.01);
    }

    #[test]
    fn kind_parse() {
        assert_eq!(AudioKind::parse("Music"), Some(AudioKind::Music));
        assert_eq!(AudioKind::parse("amb"), Some(AudioKind::Ambience));
        assert_eq!(AudioKind::parse("x"), None);
    }
}
