//! Voice Quick Edit runtime: microphone capture (push-to-talk), downmix + resampling to
//! 16 kHz mono, in-memory WAV encoding, and the two transcription backends:
//!
//! * [`transcribe_local`] — runs whisper.cpp's `whisper-cli` on a temp WAV (nothing uploaded).
//! * [`transcribe_openai`] — opt-in `POST https://api.openai.com/v1/audio/transcriptions`
//!   (multipart; the key comes from the OS secret store and is never logged).
//!
//! Capture uses rodio's microphone source (cpal: WASAPI on Windows, CoreAudio on macOS). Other
//! builds compile the same API but [`Recorder::start`] returns an error.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Sample rate whisper models expect.
pub const TARGET_RATE: u32 = 16_000;

// ------------------------------------------------------------------ DSP

/// Average interleaved channels into mono.
pub fn downmix(interleaved: &[f32], channels: u16) -> Vec<f32> {
    let c = channels.max(1) as usize;
    if c == 1 {
        return interleaved.to_vec();
    }
    interleaved.chunks(c).map(|f| f.iter().sum::<f32>() / f.len() as f32).collect()
}

/// Resample mono audio. Downsampling area-averages each output period (a box low-pass that
/// keeps speech intelligible without aliasing hiss); upsampling interpolates linearly.
pub fn resample(mono: &[f32], from: u32, to: u32) -> Vec<f32> {
    if mono.is_empty() || from == 0 || to == 0 {
        return vec![];
    }
    if from == to {
        return mono.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = ((mono.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    if ratio > 1.0 {
        for i in 0..out_len {
            let start = i as f64 * ratio;
            let end = ((i + 1) as f64 * ratio).min(mono.len() as f64);
            let (mut acc, mut w) = (0.0f64, 0.0f64);
            let mut k = start.floor() as usize;
            while (k as f64) < end && k < mono.len() {
                let lo = (k as f64).max(start);
                let hi = ((k + 1) as f64).min(end);
                let wt = hi - lo;
                if wt > 0.0 {
                    acc += mono[k] as f64 * wt;
                    w += wt;
                }
                k += 1;
            }
            out.push(if w > 0.0 { (acc / w) as f32 } else { 0.0 });
        }
    } else {
        for i in 0..out_len {
            let pos = i as f64 * ratio;
            let k = pos.floor() as usize;
            let frac = (pos - k as f64) as f32;
            let a = mono[k.min(mono.len() - 1)];
            let b = mono[(k + 1).min(mono.len() - 1)];
            out.push(a + (b - a) * frac);
        }
    }
    out
}

/// Root-mean-square level (0..=1 for normalised audio).
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Level-meter value 0..=1 from an RMS level (−60 dBFS → 0, 0 dBFS → 1).
pub fn meter(rms_level: f32) -> f32 {
    if rms_level <= 1e-6 {
        return 0.0;
    }
    ((20.0 * rms_level.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// 16-bit PCM mono WAV in memory.
pub fn wav_bytes(mono: &[f32], rate: u32) -> Result<Vec<u8>> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut cur = std::io::Cursor::new(Vec::with_capacity(44 + mono.len() * 2));
    {
        let mut w = hound::WavWriter::new(&mut cur, spec)?;
        for s in mono {
            w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16)?;
        }
        w.finalize()?;
    }
    Ok(cur.into_inner())
}

/// A finished push-to-talk recording (16 kHz mono).
#[derive(Debug, Clone)]
pub struct Recording {
    pub samples: Vec<f32>,
    pub seconds: f32,
    /// The cap was reached before the key was released.
    pub capped: bool,
    pub device: String,
}

impl Recording {
    pub fn from_native(interleaved: &[f32], channels: u16, rate: u32, capped: bool, device: String) -> Self {
        let samples = resample(&downmix(interleaved, channels), rate, TARGET_RATE);
        let seconds = samples.len() as f32 / TARGET_RATE as f32;
        Self { samples, seconds, capped, device }
    }

    pub fn wav(&self) -> Result<Vec<u8>> {
        wav_bytes(&self.samples, TARGET_RATE)
    }

    /// Quiet or very short takes are not worth transcribing (whisper hallucinates on silence).
    pub fn is_silent(&self) -> bool {
        self.seconds < 0.3 || rms(&self.samples) < 0.003
    }
}

// ------------------------------------------------------------- capture

#[cfg(any(windows, target_os = "macos"))]
mod capture {
    use super::Recording;
    use anyhow::{anyhow, Result};
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    pub struct Recorder {
        stop: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
        level: Arc<AtomicU32>,
        elapsed_ms: Arc<AtomicU64>,
        handle: Option<std::thread::JoinHandle<Result<Recording>>>,
    }

    impl Recorder {
        /// Open the default input device and start recording on a dedicated thread (the cpal
        /// stream is not `Send` on every platform, so it lives and dies there).
        pub fn start(max_seconds: u32) -> Result<Self> {
            use rodio::microphone::MicrophoneBuilder;
            use rodio::Source;
            let stop = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let level = Arc::new(AtomicU32::new(0));
            let elapsed_ms = Arc::new(AtomicU64::new(0));
            let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
            let (s2, d2, l2, e2) = (stop.clone(), done.clone(), level.clone(), elapsed_ms.clone());
            let handle = std::thread::Builder::new().name("voice-capture".into()).spawn(move || -> Result<Recording> {
                let opened = (|| -> Result<_, String> {
                    let builder = MicrophoneBuilder::new().default_device().map_err(|e| e.to_string())?.default_config().map_err(|e| e.to_string())?;
                    // Mono at 16/48 kHz when the device offers it; anything else is converted.
                    let builder = builder
                        .prefer_channel_counts([1u16.try_into().unwrap(), 2u16.try_into().unwrap()])
                        .prefer_sample_rates([16_000u32.try_into().unwrap(), 48_000u32.try_into().unwrap(), 44_100u32.try_into().unwrap()]);
                    builder.open_stream().map_err(|e| e.to_string())
                })();
                let mut mic = match opened {
                    Ok(m) => {
                        let _ = ready_tx.send(Ok(()));
                        m
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.clone()));
                        d2.store(true, Ordering::Relaxed);
                        return Err(anyhow!("microphone: {e}"));
                    }
                };
                let channels = mic.channels().get();
                let rate = mic.sample_rate().get();
                let cap = max_seconds as usize * rate as usize * channels as usize;
                let mut buf: Vec<f32> = Vec::with_capacity(cap.min(rate as usize * channels as usize * 20));
                let started = Instant::now();
                let mut window: Vec<f32> = Vec::with_capacity(rate as usize / 10);
                let mut capped = false;
                while !s2.load(Ordering::Relaxed) {
                    // Only pull what is buffered: the source's iterator blocks while it waits.
                    let available = mic.size_hint().0;
                    if available == 0 {
                        std::thread::sleep(Duration::from_millis(10));
                        e2.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                        continue;
                    }
                    for _ in 0..available {
                        let Some(s) = mic.next() else { break };
                        buf.push(s);
                        window.push(s);
                    }
                    if window.len() >= rate as usize * channels as usize / 20 {
                        l2.store(super::meter(super::rms(&window)).to_bits(), Ordering::Relaxed);
                        window.clear();
                    }
                    e2.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                    if buf.len() >= cap {
                        buf.truncate(cap);
                        capped = true;
                        break;
                    }
                }
                d2.store(true, Ordering::Relaxed);
                drop(mic); // stops the device stream before the (slower) resampling
                Ok(Recording::from_native(&buf, channels, rate, capped, "default input".into()))
            })?;
            match ready_rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Ok(())) => Ok(Self { stop, done, level, elapsed_ms, handle: Some(handle) }),
                Ok(Err(e)) => {
                    let _ = handle.join();
                    Err(anyhow!("could not open the microphone: {e}"))
                }
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    Err(anyhow!("the microphone did not start within 5 s"))
                }
            }
        }

        /// Current input level for the meter (0..=1).
        pub fn level(&self) -> f32 {
            f32::from_bits(self.level.load(Ordering::Relaxed))
        }

        pub fn elapsed(&self) -> Duration {
            Duration::from_millis(self.elapsed_ms.load(Ordering::Relaxed))
        }

        /// The cap was reached (or the device failed): call [`Self::stop`] to collect the take.
        pub fn finished(&self) -> bool {
            self.done.load(Ordering::Relaxed)
        }

        pub fn stop(mut self) -> Result<Recording> {
            self.stop.store(true, Ordering::Relaxed);
            let h = self.handle.take().ok_or_else(|| anyhow!("recorder already stopped"))?;
            h.join().map_err(|_| anyhow!("capture thread panicked"))?
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod capture {
    use super::Recording;
    use anyhow::{bail, Result};
    use std::time::Duration;

    pub struct Recorder;

    impl Recorder {
        pub fn start(_max_seconds: u32) -> Result<Self> {
            bail!("microphone capture is only available in the Windows and macOS builds")
        }
        pub fn level(&self) -> f32 {
            0.0
        }
        pub fn elapsed(&self) -> Duration {
            Duration::ZERO
        }
        pub fn finished(&self) -> bool {
            true
        }
        pub fn stop(self) -> Result<Recording> {
            bail!("microphone capture is only available in the Windows and macOS builds")
        }
    }
}

pub use capture::Recorder;

// ------------------------------------------------------- local whisper

/// `whisper-cli` arguments (flags verified against whisper.cpp v1.9.2 `examples/cli/cli.cpp`):
/// `-m` model, `-f` input, `-l` language, `-t` threads, `-nt` no timestamps, `-np` no progress
/// prints, `-otxt -of <base>` writes `<base>.txt`.
pub fn whisper_args(model: &Path, wav: &Path, out_base: &Path, language: Option<&str>, threads: usize) -> Vec<String> {
    let mut a = vec![
        "-m".to_string(),
        model.to_string_lossy().into_owned(),
        "-f".into(),
        wav.to_string_lossy().into_owned(),
        "-t".into(),
        threads.clamp(1, 16).to_string(),
        "-nt".into(),
        "-np".into(),
        "-otxt".into(),
        "-of".into(),
        out_base.to_string_lossy().into_owned(),
    ];
    if let Some(l) = language.filter(|l| !l.is_empty()) {
        a.push("-l".into());
        a.push(l.into());
    }
    a
}

/// Collapse whisper output into one prompt line, dropping non-speech tags such as
/// `[BLANK_AUDIO]`, `(music)` or `[Music]`.
pub fn clean_transcript(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        let mut l = line.trim().to_owned();
        for (open, close) in [('[', ']'), ('(', ')')] {
            while let (Some(a), Some(b)) = (l.find(open), l.find(close)) {
                if b <= a {
                    break;
                }
                let inner = &l[a + 1..b];
                let tag = inner.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c == ' ') || matches!(inner.to_ascii_lowercase().as_str(), "music" | "silence" | "inaudible" | "applause" | "laughter" | "noise");
                if !tag {
                    break;
                }
                l.replace_range(a..=b, "");
            }
        }
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if !l.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&l);
        }
    }
    out
}

fn temp_base(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    std::env::temp_dir().join(format!("gds-voice-{tag}-{}-{nanos}", std::process::id()))
}

/// Transcribe a recording with a local `whisper-cli` (blocking; run off the UI thread).
pub fn transcribe_local(whisper_cli: &Path, model: &Path, rec: &Recording, language: Option<&str>) -> Result<String> {
    if !model.is_file() {
        bail!("whisper model not found at {} — install it in Settings → Voice", model.display());
    }
    let base = temp_base("local");
    let wav = base.with_extension("wav");
    std::fs::write(&wav, rec.wav()?).with_context(|| format!("writing {}", wav.display()))?;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let mut cmd = studio_proc::std_command(whisper_cli);
    cmd.args(whisper_args(model, &wav, &base, language, threads)).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    // The Windows build loads whisper.dll / ggml*.dll from next to the exe.
    if let Some(dir) = whisper_cli.parent() {
        cmd.current_dir(dir);
    }
    let timeout = Duration::from_secs(60 + (rec.seconds as u64) * 4);
    let out = run_with_timeout(cmd, timeout);
    let txt = base.with_extension("txt");
    let text = std::fs::read_to_string(&txt).ok();
    let _ = std::fs::remove_file(&wav);
    let _ = std::fs::remove_file(&txt);
    let (status, stdout, stderr) = out?;
    if !status.success() {
        let tail: String = stderr.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        bail!("whisper-cli failed ({status}): {tail}");
    }
    Ok(clean_transcript(text.as_deref().unwrap_or(&stdout)))
}

fn run_with_timeout(mut cmd: std::process::Command, timeout: Duration) -> Result<(std::process::ExitStatus, String, String)> {
    use std::io::Read;
    let mut child = cmd.spawn().context("starting whisper-cli")?;
    let mut so = child.stdout.take();
    let mut se = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = so.as_mut() {
            let _ = o.take(1 << 20).read_to_string(&mut s);
        }
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = se.as_mut() {
            let _ = e.take(1 << 20).read_to_string(&mut s);
        }
        s
    });
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("whisper-cli timed out after {} s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok((status, t_out.join().unwrap_or_default(), t_err.join().unwrap_or_default()))
}

// -------------------------------------------------------------- OpenAI

/// The only host the OpenAI backend may contact.
pub const OPENAI_HOST: &str = "api.openai.com";

/// `multipart/form-data` body for `/v1/audio/transcriptions` (`file`, `model`, optional
/// `language` / `prompt`, `response_format=json`). Returns `(content_type, body)`.
pub fn multipart_body(wav: &[u8], model: &str, language: Option<&str>, prompt: Option<&str>, boundary: &str) -> (String, Vec<u8>) {
    let mut b: Vec<u8> = Vec::with_capacity(wav.len() + 1024);
    let mut field = |name: &str, value: &str| {
        b.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    field("model", model);
    field("response_format", "json");
    if let Some(l) = language.filter(|l| !l.is_empty()) {
        field("language", l);
    }
    if let Some(p) = prompt.filter(|p| !p.is_empty()) {
        field("prompt", p);
    }
    b.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    b.extend_from_slice(wav);
    b.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), b)
}

/// `{"text": "..."}` → the transcript; API errors (`{"error":{"message":..}}`) become errors.
pub fn parse_transcription(body: &[u8]) -> Result<String> {
    let v: serde_json::Value = serde_json::from_slice(body).context("transcription response is not JSON")?;
    if let Some(m) = v.pointer("/error/message").and_then(|m| m.as_str()) {
        bail!("OpenAI: {m}");
    }
    v.get("text").and_then(|t| t.as_str()).map(clean_transcript).ok_or_else(|| anyhow!("transcription response has no `text`"))
}

/// Upload a recording to OpenAI and return the transcript (blocking). Explicit opt-in only.
pub fn transcribe_openai(api_key: &str, model: &str, rec: &Recording, language: Option<&str>, prompt: Option<&str>) -> Result<String> {
    if api_key.trim().is_empty() {
        bail!("OPENAI_API_KEY is not set — add it in Toolchain → API keys (it is stored in the OS secret store)");
    }
    let url = format!("https://{OPENAI_HOST}/v1/audio/transcriptions");
    let wav = rec.wav()?;
    let boundary = format!("gds{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(7));
    let (ctype, body) = multipart_body(&wav, model, language, prompt, &boundary);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(crate::library::http::USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(180)))
        .tls_config(crate::library::http::tls())
        .build()
        .into();
    let mut resp = agent
        .post(&url)
        .header("Authorization", &format!("Bearer {}", api_key.trim()))
        .header("Content-Type", &ctype)
        .send(&body[..])
        // never include the request (it carries the key) in the error
        .map_err(|e| anyhow!("POST {url}: {}", e.to_string().replace(api_key.trim(), "<redacted>")))?;
    let status = resp.status().as_u16();
    let bytes = resp.body_mut().with_config().limit(4 << 20).read_to_vec().map_err(|e| anyhow!("reading transcription response: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(parse_transcription(&bytes).err().unwrap_or_else(|| anyhow!("HTTP {status}"))).with_context(|| format!("transcription failed (HTTP {status})"));
    }
    parse_transcription(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, rate: u32, secs: f32, amp: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize).map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin()).collect()
    }

    #[test]
    fn downmix_averages_channels() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5, -1.0, 1.0], 2), vec![0.5, 0.5, 0.0]);
        assert_eq!(downmix(&[0.25, 0.5], 1), vec![0.25, 0.5]);
    }

    #[test]
    fn resample_lengths_and_content() {
        let s48 = sine(440.0, 48_000, 1.0, 0.5);
        let s16 = resample(&s48, 48_000, 16_000);
        assert_eq!(s16.len(), 16_000);
        // a 440 Hz tone keeps its level through the box filter
        assert!((rms(&s16) - rms(&s48)).abs() < 0.02, "{} vs {}", rms(&s16), rms(&s48));
        let s441 = resample(&sine(300.0, 44_100, 0.5, 0.5), 44_100, 16_000);
        assert_eq!(s441.len(), 8_000);
        // upsampling 8 kHz → 16 kHz doubles the length and keeps endpoints
        let up = resample(&[0.0, 1.0, 0.0, -1.0], 8_000, 16_000);
        assert_eq!(up.len(), 8);
        assert_eq!(up[0], 0.0);
        assert!((up[1] - 0.5).abs() < 1e-6);
        assert_eq!(up[2], 1.0);
        assert_eq!(resample(&s16, 16_000, 16_000).len(), 16_000);
        assert!(resample(&[], 48_000, 16_000).is_empty());
        // a tone above the target Nyquist (12 kHz at 48 kHz) is strongly attenuated
        let hi = resample(&sine(12_000.0, 48_000, 0.5, 0.5), 48_000, 16_000);
        assert!(rms(&hi) < 0.15 && rms(&hi) < rms(&sine(12_000.0, 48_000, 0.5, 0.5)) / 2.5, "aliased energy {}", rms(&hi));
    }

    #[test]
    fn wav_is_16k_mono_pcm16() {
        let rec = Recording::from_native(&sine(220.0, 48_000, 0.5, 0.3).iter().flat_map(|s| [*s, *s]).collect::<Vec<_>>(), 2, 48_000, false, "test".into());
        assert!((rec.seconds - 0.5).abs() < 0.01);
        let bytes = rec.wav().unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        let r = hound::WavReader::new(std::io::Cursor::new(bytes.clone())).unwrap();
        let spec = r.spec();
        assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (1, 16_000, 16));
        assert_eq!(r.len() as usize, rec.samples.len());
        assert_eq!(bytes.len(), 44 + rec.samples.len() * 2);
        assert!(!rec.is_silent());
        let quiet = Recording::from_native(&vec![0.0; 48_000], 1, 48_000, false, "t".into());
        assert!(quiet.is_silent());
        // clipping is clamped, not wrapped
        let loud = wav_bytes(&[2.0, -2.0], 16_000).unwrap();
        let s: Vec<i16> = hound::WavReader::new(std::io::Cursor::new(loud)).unwrap().samples::<i16>().map(|x| x.unwrap()).collect();
        assert_eq!(s, vec![i16::MAX, -i16::MAX]);
    }

    #[test]
    fn meter_maps_dbfs() {
        assert_eq!(meter(0.0), 0.0);
        assert!((meter(1.0) - 1.0).abs() < 1e-6);
        assert!((meter(0.001) - 0.0).abs() < 1e-3); // -60 dBFS
        assert!((meter(0.0316) - 0.5).abs() < 0.01); // -30 dBFS
    }

    #[test]
    fn whisper_args_match_cli_flags() {
        let a = whisper_args(Path::new("/m/ggml-base.en.bin"), Path::new("/t/a.wav"), Path::new("/t/a"), Some("en"), 64);
        assert_eq!(a, ["-m", "/m/ggml-base.en.bin", "-f", "/t/a.wav", "-t", "16", "-nt", "-np", "-otxt", "-of", "/t/a", "-l", "en"]);
        let b = whisper_args(Path::new("m"), Path::new("w"), Path::new("o"), None, 0);
        assert!(!b.contains(&"-l".to_string()));
        assert_eq!(b[5], "1");
    }

    #[test]
    fn transcripts_are_cleaned() {
        assert_eq!(clean_transcript(" Make the jump higher.\n\n [BLANK_AUDIO]\n and faster (music) "), "Make the jump higher. and faster");
        assert_eq!(clean_transcript("[MUSIC PLAYING]"), "");
        assert_eq!(clean_transcript("set speed (to 7) please"), "set speed (to 7) please");
    }

    #[test]
    fn multipart_body_shape() {
        let (ct, body) = multipart_body(b"RIFFxxxx", "gpt-transcribe", Some("en"), None, "BOUND");
        assert_eq!(ct, "multipart/form-data; boundary=BOUND");
        let s = String::from_utf8_lossy(&body);
        assert!(s.starts_with("--BOUND\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-transcribe\r\n"));
        assert!(s.contains("name=\"response_format\"\r\n\r\njson\r\n"));
        assert!(s.contains("name=\"language\"\r\n\r\nen\r\n"));
        assert!(!s.contains("name=\"prompt\""));
        assert!(s.contains("name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFxxxx\r\n--BOUND--\r\n"));
    }

    #[test]
    fn transcription_responses() {
        assert_eq!(parse_transcription(br#"{"text":"Add a dash ability.","usage":{"type":"duration","seconds":3}}"#).unwrap(), "Add a dash ability.");
        let e = parse_transcription(br#"{"error":{"message":"Incorrect API key provided","type":"invalid_request_error"}}"#).unwrap_err();
        assert!(format!("{e}").contains("Incorrect API key"));
        assert!(parse_transcription(b"<html>").is_err());
        assert!(parse_transcription(b"{}").is_err());
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn capture_reports_unsupported_platform() {
        assert!(Recorder::start(5).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn local_backend_runs_cli_and_reads_txt() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        // fake whisper-cli: writes "<-of>.txt" like the real one does
        let fake = dir.path().join("whisper-cli");
        std::fs::write(&fake, "#!/bin/sh\nwhile [ $# -gt 0 ]; do if [ \"$1\" = -of ]; then out=\"$2\"; fi; shift; done\nprintf ' Make the jump higher.\\n[BLANK_AUDIO]\\n' > \"$out.txt\"\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let model = dir.path().join("ggml-base.en.bin");
        std::fs::write(&model, b"model").unwrap();
        let rec = Recording::from_native(&sine(200.0, 16_000, 1.0, 0.3), 1, 16_000, false, "t".into());
        assert_eq!(transcribe_local(&fake, &model, &rec, Some("en")).unwrap(), "Make the jump higher.");
        assert!(transcribe_local(&fake, &dir.path().join("missing.bin"), &rec, None).is_err());
    }

    #[test]
    #[ignore = "live: needs OPENAI_API_KEY and network; sends a 1 s test tone to OpenAI"]
    fn live_openai_transcription() {
        let key = std::env::var("OPENAI_API_KEY").unwrap();
        let rec = Recording::from_native(&sine(200.0, 16_000, 1.0, 0.3), 1, 16_000, false, "t".into());
        let r = transcribe_openai(&key, "gpt-transcribe", &rec, Some("en"), None);
        assert!(r.is_ok(), "{r:?}");
    }
}
