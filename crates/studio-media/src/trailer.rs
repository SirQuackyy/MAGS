//! Trailer post-processing with ffmpeg (the studio's toolchain already installs it:
//! winget `Gyan.FFmpeg` on Windows, Homebrew `ffmpeg` on macOS): motion / scene-change
//! scoring, auto-cut highlight reels with crossfades, size-capped GIFs, frame grabs for
//! screenshot sets, PNG-sequence encoding (capture fallback) and title overlays.
//!
//! The pure parts (scoring, segment picking, filter graphs, argument lists) are unit
//! tested; the runners only spawn ffmpeg through `studio_proc` (no console windows) with
//! explicit argument vectors — no shell, so file names never need shell quoting.

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// Analysis resolution / rate (cheap: 64×36 grey at 4 fps).
pub const SAMPLE_W: u32 = 64;
pub const SAMPLE_H: u32 = 36;
pub const SAMPLE_FPS: f32 = 4.0;

#[derive(Debug, Clone)]
pub struct Ffmpeg {
    pub exe: PathBuf,
}

impl Ffmpeg {
    /// Explicit path, else `ffmpeg` on PATH.
    pub fn resolve(override_path: Option<&Path>) -> Result<Self> {
        studio_proc::Tool::Ffmpeg
            .resolve(override_path)
            .map(|exe| Self { exe })
            .ok_or_else(|| anyhow!("ffmpeg not found — install it from the Setup tab (FFmpeg) or set its path"))
    }

    pub fn run(&self, args: &[String], timeout: Duration) -> Result<Vec<u8>> {
        let (ok, out, err) = run_capture(&self.exe, args, timeout)?;
        if !ok {
            bail!("ffmpeg failed: {}", String::from_utf8_lossy(&err).trim().lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
        }
        Ok(out)
    }

    fn list(&self, what: &str) -> String {
        run_capture(&self.exe, &["-hide_banner".into(), what.into()], Duration::from_secs(20)).map(|(_, o, _)| String::from_utf8_lossy(&o).into_owned()).unwrap_or_default()
    }

    /// Encoder / filter availability of this build.
    pub fn capabilities(&self) -> Caps {
        let enc = self.list("-encoders");
        let fil = self.list("-filters");
        let has = |s: &str, name: &str| s.lines().any(|l| l.split_whitespace().nth(1) == Some(name));
        Caps { libx264: has(&enc, "libx264"), xfade: has(&fil, "xfade"), drawtext: has(&fil, "drawtext") }
    }

    /// Duration / size / fps from `ffmpeg -i` (stderr; exit code 1 is expected).
    pub fn probe(&self, input: &Path) -> Result<VideoInfo> {
        let (_, _, err) = run_capture(&self.exe, &["-hide_banner".into(), "-i".into(), path_arg(input)], Duration::from_secs(30))?;
        parse_probe(&String::from_utf8_lossy(&err)).with_context(|| format!("could not read video info of {}", input.display()))
    }

    /// Grey 64×36 frames at [`SAMPLE_FPS`].
    pub fn sample_frames(&self, input: &Path, timeout: Duration) -> Result<Vec<Vec<u8>>> {
        let raw = self.run(&sample_args(input), timeout)?;
        let n = (SAMPLE_W * SAMPLE_H) as usize;
        Ok(raw.chunks_exact(n).map(|c| c.to_vec()).collect())
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Caps {
    pub libx264: bool,
    pub xfade: bool,
    pub drawtext: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub duration: f32,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub has_audio: bool,
}

/// Spawn hidden, collect stdout/stderr on threads (no pipe deadlocks), kill on timeout.
fn run_capture(exe: &Path, args: &[String], timeout: Duration) -> Result<(bool, Vec<u8>, Vec<u8>)> {
    let mut child = studio_proc::std_command(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {}", exe.display()))?;
    let mut so = child.stdout.take().context("stdout")?;
    let mut se = child.stderr.take().context("stderr")?;
    let t_out = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = so.read_to_end(&mut b);
        b
    });
    let t_err = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = se.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("ffmpeg timed out after {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = t_out.join().unwrap_or_default();
    let err = t_err.join().unwrap_or_default();
    Ok((status.success(), out, err))
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn f3(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

pub fn parse_probe(stderr: &str) -> Option<VideoInfo> {
    let mut info = VideoInfo::default();
    let d = stderr.split("Duration: ").nth(1)?.split(',').next()?.trim();
    let mut parts = d.split(':');
    let (h, m, s) = (parts.next()?.parse::<f32>().ok()?, parts.next()?.parse::<f32>().ok()?, parts.next()?.parse::<f32>().ok()?);
    info.duration = h * 3600.0 + m * 60.0 + s;
    for line in stderr.lines() {
        if line.contains("Video:") && info.width == 0 {
            for tok in line.split([',', ' ']) {
                if let Some((w, h)) = tok.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                        if w >= 16 && h >= 16 {
                            info.width = w;
                            info.height = h;
                            break;
                        }
                    }
                }
            }
            if let Some(i) = line.find(" fps") {
                let head = &line[..i];
                if let Some(v) = head.rsplit([',', ' ']).next().and_then(|v| v.parse::<f32>().ok()) {
                    info.fps = v;
                }
            }
        }
        if line.contains("Audio:") {
            info.has_audio = true;
        }
    }
    Some(info)
}

pub fn sample_args(input: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        path_arg(input),
        "-an".into(),
        "-vf".into(),
        format!("fps={},scale={SAMPLE_W}:{SAMPLE_H}:flags=area,format=gray", f3(SAMPLE_FPS)),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "gray".into(),
        "-".into(),
    ]
}

// ---------------------------------------------------------------- scoring

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecondScore {
    pub t: f32,
    /// Mean absolute frame difference (0..1).
    pub motion: f32,
    /// Largest histogram change in this second (0..1); > 0.35 is a cut.
    pub scene_change: f32,
    pub brightness: f32,
    pub score: f32,
}

fn hist16(f: &[u8]) -> [f32; 16] {
    let mut h = [0f32; 16];
    for &p in f {
        h[(p >> 4) as usize] += 1.0;
    }
    let n = f.len().max(1) as f32;
    h.iter_mut().for_each(|v| *v /= n);
    h
}

/// Per-second interest score from sampled grey frames.
/// score = motion + 0.5·min(scene change, 1), damped ×0.3 for near-black seconds
/// (fades, loading screens) and ×0.5 for seconds without any motion.
pub fn score_seconds(frames: &[Vec<u8>], sample_fps: f32) -> Vec<SecondScore> {
    if frames.is_empty() {
        return vec![];
    }
    let per = sample_fps.max(1.0);
    let secs = ((frames.len() as f32) / per).ceil() as usize;
    let mut out = Vec::with_capacity(secs);
    let mut prev_hist: Option<[f32; 16]> = None;
    let mut acc: Vec<(f32, f32, f32)> = vec![(0.0, 0.0, 0.0); secs];
    let mut counts = vec![0u32; secs];
    for (i, f) in frames.iter().enumerate() {
        let s = ((i as f32) / per) as usize;
        let s = s.min(secs - 1);
        let bright = f.iter().map(|&p| p as f32).sum::<f32>() / f.len().max(1) as f32 / 255.0;
        let motion = if i > 0 && frames[i - 1].len() == f.len() {
            f.iter().zip(&frames[i - 1]).map(|(a, b)| (*a as f32 - *b as f32).abs()).sum::<f32>() / f.len().max(1) as f32 / 255.0
        } else {
            0.0
        };
        let h = hist16(f);
        let scene = prev_hist.map(|p| 0.5 * p.iter().zip(h.iter()).map(|(a, b)| (a - b).abs()).sum::<f32>()).unwrap_or(0.0);
        prev_hist = Some(h);
        acc[s].0 += motion;
        acc[s].1 = acc[s].1.max(scene);
        acc[s].2 += bright;
        counts[s] += 1;
    }
    for s in 0..secs {
        let n = counts[s].max(1) as f32;
        let (motion, scene, bright) = (acc[s].0 / n, acc[s].1, acc[s].2 / n);
        let mut score = motion + 0.5 * scene.min(1.0);
        if bright < 0.06 {
            score *= 0.3;
        }
        if motion < 0.002 {
            score *= 0.5;
        }
        out.push(SecondScore { t: s as f32, motion, scene_change: scene, brightness: bright, score });
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub start: f32,
    pub end: f32,
}

impl Segment {
    pub fn len(&self) -> f32 {
        self.end - self.start
    }
    pub fn is_empty(&self) -> bool {
        self.len() <= 0.0
    }
}

/// Length of `n` segments of `seg` seconds joined with `xfade` crossfades.
pub fn joined_len(lens: &[f32], xfade: f32) -> f32 {
    lens.iter().sum::<f32>() - xfade * lens.len().saturating_sub(1) as f32
}

/// Choose non-overlapping `seg_len` windows (starting on whole seconds) with the highest
/// summed score until the crossfaded cut reaches `target` seconds; returned in time order.
/// Sources shorter than the target are used whole.
pub fn pick_highlights(scores: &[SecondScore], duration: f32, seg_len: f32, target: f32, xfade: f32) -> Vec<Segment> {
    let seg_len = seg_len.clamp(1.0, 15.0);
    let xfade = xfade.clamp(0.0, seg_len / 2.0);
    if duration <= target + 0.01 || scores.is_empty() {
        return vec![Segment { start: 0.0, end: duration.max(0.0) }];
    }
    let need = (((target - xfade) / (seg_len - xfade).max(0.1)).ceil() as usize).max(1);
    let secs = scores.len();
    let win = seg_len.ceil() as usize;
    let mut used = vec![false; secs];
    let mut chosen: Vec<usize> = vec![];
    while chosen.len() < need {
        let mut best: Option<(f32, usize)> = None;
        for s in 0..secs {
            if s as f32 + seg_len > duration + 1e-3 || s + win > secs {
                break;
            }
            if used[s..s + win].iter().any(|u| *u) {
                continue;
            }
            let sc: f32 = scores[s..s + win].iter().map(|x| x.score).sum();
            if best.is_none_or(|(b, _)| sc > b + 1e-6) {
                best = Some((sc, s));
            }
        }
        let Some((_, s)) = best else { break };
        used[s..s + win].iter_mut().for_each(|u| *u = true);
        chosen.push(s);
    }
    chosen.sort_unstable();
    chosen.into_iter().map(|s| Segment { start: s as f32, end: (s as f32 + seg_len).min(duration) }).collect()
}

/// `-filter_complex` graph: trim → normalise each segment → xfade chain (or concat) →
/// fade in/out. Output label `[out]`.
pub fn highlight_filter(segs: &[Segment], xfade: f32, width: u32, height: u32, fps: u32, use_xfade: bool) -> String {
    let mut g = vec![];
    for (k, s) in segs.iter().enumerate() {
        g.push(format!(
            "[0:v]trim=start={}:end={},setpts=PTS-STARTPTS,fps={fps},scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p[v{k}]",
            f3(s.start),
            f3(s.end)
        ));
    }
    let lens: Vec<f32> = segs.iter().map(Segment::len).collect();
    let total;
    let last = if segs.len() == 1 {
        total = lens[0];
        "v0".to_string()
    } else if use_xfade && xfade > 0.0 {
        let mut acc = lens[0];
        let mut label = "v0".to_string();
        for (k, l) in lens.iter().enumerate().skip(1) {
            let out = format!("x{k}");
            g.push(format!("[{label}][v{k}]xfade=transition=fade:duration={}:offset={}[{out}]", f3(xfade), f3(acc - xfade)));
            acc += l - xfade;
            label = out;
        }
        total = acc;
        label
    } else {
        let ins: String = (0..segs.len()).map(|k| format!("[v{k}]")).collect();
        g.push(format!("{ins}concat=n={}:v=1:a=0[cat]", segs.len()));
        total = lens.iter().sum();
        "cat".to_string()
    };
    let fade_out = 0.6f32.min(total / 4.0);
    g.push(format!("[{last}]fade=t=in:st=0:d={},fade=t=out:st={}:d={}[out]", f3(0.4f32.min(total / 4.0)), f3((total - fade_out).max(0.0)), f3(fade_out)));
    g.join(";")
}

#[derive(Debug, Clone)]
pub struct HighlightOptions {
    pub target_sec: f32,
    pub segment_sec: f32,
    pub xfade_sec: f32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Optional music bed (faded in/out, cut to length).
    pub music: Option<PathBuf>,
}

impl Default for HighlightOptions {
    fn default() -> Self {
        Self { target_sec: 30.0, segment_sec: 3.0, xfade_sec: 0.5, width: 1920, height: 1080, fps: 30, music: None }
    }
}

pub fn highlight_args(input: &Path, output: &Path, segs: &[Segment], o: &HighlightOptions, caps: Caps) -> Vec<String> {
    let total = if caps.xfade { joined_len(&segs.iter().map(Segment::len).collect::<Vec<_>>(), o.xfade_sec) } else { segs.iter().map(Segment::len).sum() };
    let total = total.min(o.target_sec.max(1.0));
    let mut a: Vec<String> = vec!["-y".into(), "-hide_banner".into(), "-v".into(), "error".into(), "-i".into(), path_arg(input)];
    if let Some(m) = &o.music {
        a.extend(["-i".into(), path_arg(m)]);
    }
    a.extend(["-filter_complex".into(), highlight_filter(segs, o.xfade_sec, o.width, o.height, o.fps, caps.xfade), "-map".into(), "[out]".into()]);
    if o.music.is_some() {
        a.extend([
            "-map".into(),
            "1:a:0".into(),
            "-af".into(),
            format!("afade=t=in:st=0:d=1,afade=t=out:st={}:d=1.5", f3((total - 1.5).max(0.0))),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "192k".into(),
        ]);
    } else {
        a.push("-an".into());
    }
    a.extend(["-t".into(), f3(total)]);
    a.extend(video_codec(caps));
    a.extend(["-movflags".into(), "+faststart".into(), path_arg(output)]);
    a
}

fn video_codec(caps: Caps) -> Vec<String> {
    if caps.libx264 {
        ["-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p"].iter().map(|s| s.to_string()).collect()
    } else {
        ["-c:v", "mpeg4", "-q:v", "3", "-pix_fmt", "yuv420p"].iter().map(|s| s.to_string()).collect()
    }
}

/// One GIF attempt: palette generated from the clip itself.
pub fn gif_args(input: &Path, output: &Path, start: f32, dur: f32, width: u32, fps: u32) -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-ss".into(),
        f3(start),
        "-t".into(),
        f3(dur),
        "-i".into(),
        path_arg(input),
        "-vf".into(),
        format!("fps={fps},scale={width}:-2:flags=lanczos,split[s0][s1];[s0]palettegen=max_colors=128:stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle"),
        "-loop".into(),
        "0".into(),
        path_arg(output),
    ]
}

/// (width, fps) attempts from best to smallest.
pub const GIF_LADDER: &[(u32, u32)] = &[(640, 15), (560, 15), (480, 12), (400, 12), (320, 10), (256, 10), (200, 8)];

pub fn frame_args(input: &Path, t: f32, output: &Path) -> Vec<String> {
    vec!["-y".into(), "-hide_banner".into(), "-v".into(), "error".into(), "-ss".into(), f3(t), "-i".into(), path_arg(input), "-frames:v".into(), "1".into(), path_arg(output)]
}

/// Encode `dir/frame_00000.png…` (the bridge's capture fallback) to MP4.
pub fn sequence_args(dir: &Path, fps: u32, output: &Path, caps: Caps) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        path_arg(&dir.join("frame_%05d.png")),
        "-vf".into(),
        "pad=ceil(iw/2)*2:ceil(ih/2)*2".into(),
    ];
    a.extend(video_codec(caps));
    a.extend(["-movflags".into(), "+faststart".into(), path_arg(output)]);
    a
}

/// Escape a path for a filter option value inside single quotes (both filtergraph levels):
/// forward slashes, `:` → `\:`. Paths containing `'` are rejected by the caller.
pub fn filter_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").replace(':', "\\:")
}

/// Title overlay on a still image via drawtext (text read from `textfile`, so no escaping).
pub fn title_args(input: &Path, output: &Path, textfile: &Path, font: &Path, img_h: u32) -> Result<Vec<String>> {
    for p in [textfile, font] {
        if p.to_string_lossy().contains('\'') {
            bail!("path contains a quote: {}", p.display());
        }
    }
    let size = ((img_h as f32) * 0.11).round().max(12.0) as u32;
    let border = (img_h / 180).max(2);
    Ok(vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        path_arg(input),
        "-vf".into(),
        format!(
            "drawtext=fontfile='{}':textfile='{}':fontcolor=white:fontsize={size}:x=(w-text_w)/2:y=h*0.80-text_h/2:borderw={border}:bordercolor=black@0.65",
            filter_path(font),
            filter_path(textfile)
        ),
        path_arg(output),
    ])
}

/// A bold system font for title overlays.
pub fn default_font() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = vec![];
    if cfg!(windows) {
        let win = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        for f in ["segoeuib.ttf", "arialbd.ttf", "arial.ttf"] {
            c.push(win.join("Fonts").join(f));
        }
    } else if cfg!(target_os = "macos") {
        for f in ["/System/Library/Fonts/Supplemental/Arial Bold.ttf", "/Library/Fonts/Arial Bold.ttf", "/System/Library/Fonts/Supplemental/Arial.ttf"] {
            c.push(f.into());
        }
    } else {
        for f in ["/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf", "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf", "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf"] {
            c.push(f.into());
        }
    }
    c.into_iter().find(|p| p.is_file())
}

// ---------------------------------------------------------------- runners

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HighlightReport {
    pub output: String,
    pub source: VideoInfo,
    pub segments: Vec<Segment>,
    pub length_sec: f32,
    pub crossfades: bool,
    pub encoder: &'static str,
    pub top_seconds: Vec<SecondScore>,
}

/// Score `input` and render a `target_sec` highlight cut to `output`.
pub fn make_highlights(ff: &Ffmpeg, input: &Path, output: &Path, o: &HighlightOptions) -> Result<HighlightReport> {
    let info = ff.probe(input)?;
    if info.duration < 1.0 {
        bail!("{} is shorter than a second", input.display());
    }
    let caps = ff.capabilities();
    let frames = ff.sample_frames(input, Duration::from_secs(600))?;
    let scores = score_seconds(&frames, SAMPLE_FPS);
    let segs = pick_highlights(&scores, info.duration, o.segment_sec, o.target_sec, if caps.xfade { o.xfade_sec } else { 0.0 });
    if let Some(d) = output.parent() {
        std::fs::create_dir_all(d)?;
    }
    ff.run(&highlight_args(input, output, &segs, o, caps), Duration::from_secs(1800))?;
    let mut top = scores.clone();
    top.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
    top.truncate(10);
    let lens: Vec<f32> = segs.iter().map(Segment::len).collect();
    Ok(HighlightReport {
        output: output.to_string_lossy().replace('\\', "/"),
        length_sec: (if caps.xfade { joined_len(&lens, o.xfade_sec) } else { lens.iter().sum() }).min(o.target_sec),
        source: info,
        segments: segs,
        crossfades: caps.xfade,
        encoder: if caps.libx264 { "libx264" } else { "mpeg4" },
        top_seconds: top,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GifReport {
    pub output: String,
    pub start: f32,
    pub duration: f32,
    pub width: u32,
    pub fps: u32,
    pub bytes: u64,
    pub within_limit: bool,
}

/// GIF of the most interesting `dur` seconds (or from `start`) no larger than `max_bytes`.
pub fn make_gif(ff: &Ffmpeg, input: &Path, output: &Path, start: Option<f32>, dur: f32, max_bytes: u64) -> Result<GifReport> {
    let info = ff.probe(input)?;
    let dur = dur.clamp(1.0, 30.0).min(info.duration.max(1.0));
    let start = match start {
        Some(s) => s.clamp(0.0, (info.duration - dur).max(0.0)),
        None => {
            let frames = ff.sample_frames(input, Duration::from_secs(600))?;
            let scores = score_seconds(&frames, SAMPLE_FPS);
            pick_highlights(&scores, info.duration, dur, dur, 0.0).first().map(|s| s.start).unwrap_or(0.0)
        }
    };
    if let Some(d) = output.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut last = None;
    for &(w, fps) in GIF_LADDER {
        ff.run(&gif_args(input, output, start, dur, w, fps), Duration::from_secs(600))?;
        let bytes = std::fs::metadata(output)?.len();
        last = Some((w, fps, bytes));
        if bytes <= max_bytes {
            break;
        }
    }
    let (width, fps, bytes) = last.context("no GIF attempt ran")?;
    Ok(GifReport { output: output.to_string_lossy().replace('\\', "/"), start, duration: dur, width, fps, bytes, within_limit: bytes <= max_bytes })
}

/// Grab `count` stills at the highest-scoring moments (≥ 2 s apart) into `out_dir`.
pub fn grab_screenshots(ff: &Ffmpeg, input: &Path, out_dir: &Path, count: usize) -> Result<Vec<PathBuf>> {
    let info = ff.probe(input)?;
    let frames = ff.sample_frames(input, Duration::from_secs(600))?;
    let times = screenshot_times(&score_seconds(&frames, SAMPLE_FPS), info.duration, count);
    std::fs::create_dir_all(out_dir)?;
    let mut out = vec![];
    for (i, t) in times.iter().enumerate() {
        let p = out_dir.join(format!("shot_{:02}_{:05.1}s.png", i + 1, t));
        ff.run(&frame_args(input, *t, &p), Duration::from_secs(60))?;
        out.push(p);
    }
    Ok(out)
}

/// Mid-second timestamps of the best seconds, at least 2 s apart, in time order.
pub fn screenshot_times(scores: &[SecondScore], duration: f32, count: usize) -> Vec<f32> {
    let mut idx: Vec<usize> = (0..scores.len()).filter(|&i| scores[i].brightness >= 0.06).collect();
    idx.sort_by(|a, b| scores[*b].score.partial_cmp(&scores[*a].score).unwrap());
    let mut picked: Vec<f32> = vec![];
    for i in idx {
        let t = (scores[i].t + 0.5).min((duration - 0.05).max(0.0));
        if picked.iter().all(|p| (p - t).abs() >= 2.0) {
            picked.push(t);
        }
        if picked.len() >= count {
            break;
        }
    }
    picked.sort_by(|a, b| a.partial_cmp(b).unwrap());
    picked
}

/// Burn `title` onto a still (uses the system bold font unless `font` is given).
pub fn overlay_title(ff: &Ffmpeg, input: &Path, output: &Path, title: &str, font: Option<&Path>) -> Result<()> {
    let caps = ff.capabilities();
    if !caps.drawtext {
        bail!("this ffmpeg build has no drawtext filter (needs libfreetype) — the image was exported without a title");
    }
    let font = font.map(Path::to_path_buf).or_else(default_font).context("no system font found for the title overlay; pass a .ttf")?;
    let h = image::image_dimensions(input).with_context(|| format!("read {}", input.display()))?.1;
    let txt = output.with_extension("title.txt");
    std::fs::write(&txt, title.trim())?;
    let r = ff.run(&title_args(input, output, &txt, &font, h)?, Duration::from_secs(60));
    let _ = std::fs::remove_file(&txt);
    r.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: u8) -> Vec<u8> {
        vec![v; (SAMPLE_W * SAMPLE_H) as usize]
    }

    fn noisy(seed: u32) -> Vec<u8> {
        (0..SAMPLE_W * SAMPLE_H).map(|i| ((i ^ seed.wrapping_mul(0x9E37_79B9)).wrapping_mul(2_654_435_761) >> 24) as u8).collect()
    }

    #[test]
    fn probe_parsing() {
        let err = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'trailer.mp4':\n  Duration: 00:01:02.50, start: 0.000000, bitrate: 8000 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 1920x1080 [SAR 1:1 DAR 16:9], 7871 kb/s, 30 fps, 30 tbr, 15360 tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, stereo, fltp, 128 kb/s\nAt least one output file must be specified\n";
        let i = parse_probe(err).unwrap();
        assert_eq!(i, VideoInfo { duration: 62.5, width: 1920, height: 1080, fps: 30.0, has_audio: true });
        assert!(parse_probe("garbage").is_none());
    }

    #[test]
    fn scoring_prefers_motion_and_cuts_and_damps_black() {
        let fps = SAMPLE_FPS as usize;
        let mut frames = vec![];
        // 0-2 s static grey, 2-4 s busy, 4-6 s black, 6-7 hard cut to white then static
        for _ in 0..2 * fps {
            frames.push(frame(120));
        }
        for i in 0..2 * fps {
            frames.push(noisy(i as u32));
        }
        for _ in 0..2 * fps {
            frames.push(frame(2));
        }
        frames.push(frame(250));
        for _ in 1..fps {
            frames.push(frame(250));
        }
        let s = score_seconds(&frames, SAMPLE_FPS);
        assert_eq!(s.len(), 7);
        assert!(s[2].score > s[0].score * 10.0 + 0.01, "{s:?}");
        assert!(s[6].scene_change > 0.9, "cut detected: {}", s[6].scene_change);
        assert!(s[5].score < 0.01, "black + static second is worthless");
        for busy in [2, 3] {
            for dull in [0, 1, 5] {
                assert!(s[busy].score > s[dull].score + 0.1, "{s:?}");
            }
        }
    }

    fn flat_scores(n: usize, hot: &[usize]) -> Vec<SecondScore> {
        (0..n).map(|i| SecondScore { t: i as f32, motion: 0.0, scene_change: 0.0, brightness: 0.5, score: if hot.contains(&i) { 1.0 } else { 0.01 } }).collect()
    }

    #[test]
    fn highlight_picking() {
        let s = flat_scores(120, &[10, 11, 12, 50, 51, 90]);
        let segs = pick_highlights(&s, 120.0, 3.0, 30.0, 0.5);
        // ceil((30-0.5)/(3-0.5)) = 12 segments, non-overlapping, time ordered, hot spots included
        assert_eq!(segs.len(), 12);
        assert!(segs.windows(2).all(|w| w[0].end <= w[1].start));
        assert!(segs.iter().any(|g| g.start <= 10.0 && g.end >= 13.0));
        assert!(segs.iter().any(|g| g.start <= 50.0 && g.end >= 52.0));
        assert!(joined_len(&segs.iter().map(Segment::len).collect::<Vec<_>>(), 0.5) >= 30.0);
        // short sources are used whole
        assert_eq!(pick_highlights(&flat_scores(20, &[]), 20.0, 3.0, 30.0, 0.5), vec![Segment { start: 0.0, end: 20.0 }]);
        // not enough material for 12 non-overlapping windows: as many as fit
        let few = pick_highlights(&flat_scores(32, &[]), 32.0, 3.0, 30.0, 0.5);
        assert_eq!(few.len(), 10);
    }

    #[test]
    fn filter_graph_and_args() {
        let segs = [Segment { start: 2.0, end: 5.0 }, Segment { start: 10.0, end: 13.0 }, Segment { start: 20.0, end: 23.0 }];
        let g = highlight_filter(&segs, 0.5, 1280, 720, 30, true);
        assert!(g.contains("[0:v]trim=start=2:end=5,setpts=PTS-STARTPTS,fps=30,scale=1280:720"));
        assert!(g.contains("[v0][v1]xfade=transition=fade:duration=0.5:offset=2.5[x1]"));
        assert!(g.contains("[x1][v2]xfade=transition=fade:duration=0.5:offset=5[x2]"));
        assert!(g.ends_with("[x2]fade=t=in:st=0:d=0.4,fade=t=out:st=7.4:d=0.6[out]"), "{g}");
        let cat = highlight_filter(&segs, 0.5, 1280, 720, 30, false);
        assert!(cat.contains("[v0][v1][v2]concat=n=3:v=1:a=0[cat]") && cat.contains("fade=t=out:st=8.4"));
        let caps = Caps { libx264: true, xfade: true, drawtext: true };
        let a = highlight_args(Path::new("in.mp4"), Path::new("out.mp4"), &segs, &HighlightOptions { target_sec: 30.0, ..Default::default() }, caps);
        let i = a.iter().position(|x| x == "-t").unwrap();
        assert_eq!(a[i + 1], "8");
        assert!(a.contains(&"-an".to_string()) && a.contains(&"libx264".to_string()) && a.last().unwrap() == "out.mp4");
        let m = highlight_args(Path::new("in.mp4"), Path::new("o.mp4"), &segs, &HighlightOptions { music: Some("bed.ogg".into()), ..Default::default() }, Caps::default());
        assert!(m.contains(&"1:a:0".to_string()) && m.contains(&"mpeg4".to_string()) && !m.contains(&"-an".to_string()));
        let gif = gif_args(Path::new("in.mp4"), Path::new("o.gif"), 1.5, 6.0, 480, 12);
        assert!(gif.iter().any(|x| x.starts_with("fps=12,scale=480:-2") && x.contains("palettegen") && x.contains("paletteuse")));
        assert_eq!(frame_args(Path::new("a.mp4"), 3.25, Path::new("s.png"))[5], "3.25");
        let seq = sequence_args(Path::new("cap"), 30, Path::new("t.mp4"), caps);
        assert!(seq.iter().any(|x| x.ends_with("frame_%05d.png")));
    }

    #[test]
    fn title_overlay_args_escape_paths() {
        assert_eq!(filter_path(Path::new(r"C:\Windows\Fonts\arialbd.ttf")), "C\\:/Windows/Fonts/arialbd.ttf");
        let a = title_args(Path::new("in.png"), Path::new("out.png"), Path::new("/tmp/t.txt"), Path::new("/f/Arial Bold.ttf"), 430).unwrap();
        let vf = &a[a.iter().position(|x| x == "-vf").unwrap() + 1];
        assert!(vf.contains("fontfile='/f/Arial Bold.ttf'") && vf.contains("textfile='/tmp/t.txt'") && vf.contains("fontsize=47") && vf.contains("borderw=2"));
        assert!(title_args(Path::new("a"), Path::new("b"), Path::new("it's.txt"), Path::new("f.ttf"), 100).is_err());
    }

    /// Real ffmpeg end to end (run with `cargo test -- --ignored` where ffmpeg is installed):
    /// synthesises a 40 s test video, then cuts highlights, a GIF, screenshots and a titled image.
    #[test]
    #[ignore]
    fn ffmpeg_live() {
        let ff = Ffmpeg::resolve(None).expect("ffmpeg on PATH");
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src.mp4");
        let caps = ff.capabilities();
        let mut gen: Vec<String> = ["-y", "-hide_banner", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=40"].iter().map(|s| s.to_string()).collect();
        gen.extend(video_codec(caps));
        gen.push(path_arg(&src));
        ff.run(&gen, Duration::from_secs(120)).unwrap();
        let info = ff.probe(&src).unwrap();
        assert!((info.duration - 40.0).abs() < 0.5 && info.width == 640);
        let out = t.path().join("hl.mp4");
        let r = make_highlights(&ff, &src, &out, &HighlightOptions { target_sec: 30.0, width: 640, height: 360, ..Default::default() }).unwrap();
        let cut = ff.probe(&out).unwrap();
        assert!((cut.duration - r.length_sec).abs() < 1.0, "{cut:?} vs {}", r.length_sec);
        let g = make_gif(&ff, &src, &t.path().join("a.gif"), None, 4.0, 4 * 1024 * 1024).unwrap();
        assert!(g.bytes > 0);
        let shots = grab_screenshots(&ff, &src, &t.path().join("shots"), 3).unwrap();
        assert_eq!(shots.len(), 3);
        if caps.drawtext && default_font().is_some() {
            overlay_title(&ff, &shots[0], &t.path().join("titled.png"), "Test Game", None).unwrap();
        }
    }

    #[test]
    fn screenshot_moments_are_spread_out() {
        let s = flat_scores(30, &[5, 6, 7, 20]);
        let t = screenshot_times(&s, 30.0, 3);
        assert_eq!(t.len(), 3);
        assert!(t.windows(2).all(|w| w[1] - w[0] >= 2.0));
        assert!(t.contains(&20.5));
    }
}
