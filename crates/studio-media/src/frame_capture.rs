//! Materialize verified Unity frames before exposing them in desktop and role-tool previews.

use anyhow::{ensure, Context, Result};
use image::{
    codecs::gif::{GifEncoder, Repeat},
    Delay, Frame as ImageFrame,
};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, ErrorKind, Read},
    path::{Component, Path, PathBuf},
};

/// The requested capture, correlated to the Unity reply when an ID is available.
pub struct Request<'a> {
    pub prefab: &'a str,
    pub size: u32,
    pub times: &'a [f64],
    pub bridge_id: Option<&'a str>,
    pub gif: bool,
}

pub struct Frame {
    pub path: PathBuf,
    pub seconds: f64,
    pub particles: Option<u64>,
}

pub struct Capture {
    directory: tempfile::TempDir,
    reply: Value,
    pub sheet: PathBuf,
    pub layout: crate::contact_sheet::SheetLayout,
    pub frames: Vec<Frame>,
    pub gif: Option<PathBuf>,
    pub gif_error: Option<String>,
}

enum Format<'a> {
    Vfx {
        bridge_id: Option<&'a str>,
        gif: bool,
    },
    Cutscene,
}

impl Capture {
    pub fn files(&self) -> impl Iterator<Item = PathBuf> + '_ {
        std::iter::once(&self.sheet)
            .chain(self.frames.iter().map(|frame| &frame.path))
            .chain(&self.gif)
            .cloned()
    }

    /// A desktop capture lives as long as this value. Agent replies can publish
    /// the complete set to the catalog before returning exact, persistent paths.
    pub fn compose(
        unity_root: &Path,
        project_root: &Path,
        output: &Path,
        request: Request<'_>,
        reply: Value,
    ) -> Result<Self> {
        let Request {
            prefab,
            size,
            times,
            bridge_id,
            gif,
        } = request;
        ensure!(
            (64..=1024).contains(&size) && (2..=48).contains(&times.len()),
            "Unsupported Unity VFX capture dimensions or sample count"
        );
        ensure!(
            reply["prefab"].as_str() == Some(prefab) && reply["size"].as_u64() == Some(size.into()),
            "Unexpected VFX preview prefab or resolution"
        );
        let samples = reply["frames"].as_array().context("No Unity VFX frames")?;
        ensure!(samples.len() == times.len(), "Incomplete Unity VFX preview");
        for (sample, expected) in samples.iter().zip(times) {
            let seconds = sample["t"].as_f64().context("Missing VFX frame time")?;
            ensure!(
                (seconds - expected.clamp(0., 60.)).abs() < 0.001,
                "Unexpected VFX frame time"
            );
            ensure!(
                sample["particles"].as_u64().is_some(),
                "Missing VFX particle count"
            );
        }
        Self::stage(
            unity_root,
            project_root,
            output,
            (size, size),
            Format::Vfx { bridge_id, gif },
            reply,
        )
    }

    /// Store the exact frames already verified against a Timeline request.
    pub fn compose_cutscene(
        unity_root: &Path,
        project_root: &Path,
        output: &Path,
        width: u32,
        height: u32,
        reply: Value,
    ) -> Result<Self> {
        ensure!(
            (64..=1920).contains(&width)
                && (36..=1080).contains(&height)
                && reply["width"].as_u64() == Some(width.into())
                && reply["height"].as_u64() == Some(height.into()),
            "Unexpected Timeline preview resolution"
        );
        let samples = reply["frames"].as_array().context("No Timeline frames")?;
        ensure!(
            (1..=100).contains(&samples.len()),
            "Unexpected Timeline sample count"
        );
        Self::stage(
            unity_root,
            project_root,
            output,
            (width, height),
            Format::Cutscene,
            reply,
        )
    }

    fn stage(
        unity_root: &Path,
        project_root: &Path,
        output: &Path,
        size: (u32, u32),
        format: Format<'_>,
        reply: Value,
    ) -> Result<Self> {
        let samples = reply["frames"].as_array().context("No Unity frames")?;
        let shots = unity_root.canonicalize()?.join("Library/AgentBridge/shots");
        ensure!(
            shots.canonicalize()? == shots,
            "Unity capture directory is redirected"
        );
        let folder = preview_folder(project_root, output)?;
        let directory = tempfile::Builder::new()
            .prefix(".capture-")
            .tempdir_in(folder)?;
        let mut frames = Vec::with_capacity(samples.len());
        let mut seen = HashSet::new();
        for (index, sample) in samples.iter().enumerate() {
            let seconds = sample["t"]
                .as_f64()
                .filter(|time| *time >= 0.)
                .context("Missing Unity frame time")?;
            let particles = sample["particles"].as_u64();
            let input = Path::new(
                sample["path"]
                    .as_str()
                    .context("Missing Unity frame path")?,
            );
            ensure!(
                input.is_absolute() && !input.is_symlink(),
                "Unexpected Unity capture file"
            );
            let source = input.canonicalize()?;
            ensure!(
                source.parent() == Some(&shots)
                    && source.extension().is_some_and(|ext| ext == "png")
                    && seen.insert(source.clone()),
                "Unexpected or duplicate Unity capture file"
            );
            if let Format::Vfx {
                bridge_id: Some(id),
                ..
            } = format
            {
                let expected = format!("{id}_{index:02}.png");
                ensure!(
                    source
                        .file_name()
                        .is_some_and(|name| name == expected.as_str()),
                    "VFX frame does not belong to this Unity reply"
                );
            }
            let shot = if matches!(format, Format::Cutscene) {
                sample["shot"]
                    .as_str()
                    .filter(|name| {
                        !name.is_empty()
                            && name.len() <= 64
                            && name
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                    })
                    .context("Unexpected Timeline shot label")?
            } else {
                ""
            };
            let frame_name = if shot.is_empty() {
                let milliseconds = format!("{seconds:.3}");
                let timestamp = if milliseconds.parse::<f64>().ok() == Some(seconds) {
                    milliseconds
                } else {
                    seconds.to_string()
                };
                format!("frame_{index:03}-{timestamp}s.png")
            } else {
                format!("frame_{index:03}-{shot}-{seconds:.3}s.png")
            };
            let path = directory.path().join(frame_name);
            copy_png(&source, &path, size)?;
            frames.push(Frame {
                path,
                seconds,
                particles,
            });
        }
        let paths: Vec<_> = frames.iter().map(|frame| frame.path.clone()).collect();
        let sheet = directory.path().join("contact-sheet.png");
        let max_width = match format {
            Format::Vfx { .. } => 1600,
            Format::Cutscene => 1920,
        };
        let layout = crate::contact_sheet::compose_verified(&paths, 4, max_width, &sheet)?;
        let mut capture = Self {
            directory,
            reply,
            sheet,
            layout,
            frames,
            gif: None,
            gif_error: None,
        };
        if matches!(format, Format::Vfx { gif: true, .. }) {
            match create_gif(capture.directory.path(), &paths) {
                Ok(gif) => capture.gif = Some(gif),
                Err(error) => capture.gif_error = Some(format!("{error:#}")),
            }
        }
        Ok(capture)
    }

    /// Write a receipt for the completed files before publishing the directory.
    pub fn write_receipt(&self, bytes: &[u8]) -> Result<String> {
        let staged = self.directory.path();
        let name = staged
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix('.'))
            .context("Invalid VFX output directory")?;
        use io::Write as _;
        File::options()
            .create_new(true)
            .write(true)
            .open(staged.join(".preview.json"))?
            .write_all(bytes)?;
        Ok(name.to_owned())
    }

    /// Rename the hidden, completed directory into the project catalog in one
    /// operation. The caller owns the returned paths for the life of its result.
    pub fn publish(mut self) -> Result<Value> {
        let staged = self.directory.path();
        let name = staged
            .file_name()
            .and_then(|name| name.to_str())
            .context("Invalid VFX output directory")?;
        let parent = staged.parent().context("Missing VFX output parent")?;
        let destination = parent.join(
            name.strip_prefix('.')
                .context("Expected a staged capture")?,
        );
        let published_path = |path: &Path| -> Result<String> {
            Ok(destination
                .join(path.strip_prefix(staged)?)
                .to_string_lossy()
                .replace('\\', "/"))
        };

        let frames = self.reply["frames"]
            .as_array_mut()
            .context("Missing VFX reply frames")?;
        for (metadata, frame) in frames.iter_mut().zip(&self.frames) {
            metadata["path"] = published_path(&frame.path)?.into();
        }
        self.reply["sheet"] = published_path(&self.sheet)?.into();
        if let Some(gif) = &self.gif {
            self.reply["gif"] = published_path(gif)?.into();
        }
        if let Some(error) = &self.gif_error {
            self.reply["gif"] = serde_json::json!({"error": error});
        }
        ensure!(
            !destination.exists(),
            "VFX capture destination already exists"
        );
        fs::rename(staged, &destination)?;
        let _ = self.directory.keep();
        Ok(self.reply)
    }
}

fn preview_folder(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut folder = root.canonicalize()?;
    for component in relative.components() {
        let Component::Normal(name) = component else {
            anyhow::bail!("VFX output escapes the project");
        };
        folder.push(name);
        match fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        ensure!(
            folder.symlink_metadata()?.is_dir(),
            "VFX output directory is redirected"
        );
    }
    Ok(folder)
}

fn copy_png(source: &Path, destination: &Path, (width, height): (u32, u32)) -> Result<()> {
    ensure!(source.is_file(), "VFX capture is not a regular file");
    let mut input = File::open(source)?;
    let mut header = [0; 24];
    input.read_exact(&mut header)?;
    ensure!(
        header[..8] == *b"\x89PNG\r\n\x1a\n"
            && header[12..16] == *b"IHDR"
            && header[16..20] == width.to_be_bytes()
            && header[20..24] == height.to_be_bytes(),
        "Unity VFX frame is not a PNG at the requested resolution"
    );
    use io::Write as _;
    let mut output = File::create(destination)?;
    output.write_all(&header)?;
    let max_remaining = u64::from(width) * u64::from(height) * 4 + 64 * 1024 - header.len() as u64;
    ensure!(
        io::copy(&mut input.take(max_remaining + 1), &mut output)? <= max_remaining,
        "VFX capture exceeds the PNG size limit"
    );
    Ok(())
}

fn create_gif(directory: &Path, frames: &[PathBuf]) -> Result<PathBuf> {
    let gif = directory.join("preview.gif");
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut encoder = GifEncoder::new(file.as_file_mut());
        encoder.set_repeat(Repeat::Infinite)?;
        for path in frames {
            let image = image::open(path)?.into_rgba8();
            encoder.encode_frame(ImageFrame::from_parts(
                image,
                0,
                0,
                Delay::from_numer_denom_ms(100, 1),
            ))?;
        }
    }
    file.persist_noclobber(&gif)?;
    Ok(gif)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SIZE: u32 = 256;
    const SAMPLES: usize = 8;
    const OUTPUT: &str = ".gamedev-studio/vfx";
    const PREFAB: &str = "Assets/LanternBurst.prefab";

    fn capture(root: &Path) -> (Vec<f64>, Value) {
        let shots = root.join("Library/AgentBridge/shots");
        fs::create_dir_all(&shots).unwrap();
        let times: Vec<_> = (1..=SAMPLES).map(|i| i as f64 * 0.125).collect();
        let frames: Vec<_> = times
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                let path = shots.join(format!("test_{i:02}.png"));
                let pixels = image::RgbaImage::from_pixel(
                    SIZE,
                    SIZE,
                    image::Rgba([i as u8 * 26, 80, 160, 255]),
                );
                pixels.save(&path).unwrap();
                json!({ "path": path, "t": t, "particles": i * 3 })
            })
            .collect();
        (
            times,
            json!({ "frames": frames, "size": SIZE, "prefab": PREFAB }),
        )
    }

    fn compose(root: &Path, times: &[f64], reply: &Value, gif: bool) -> Result<Capture> {
        Capture::compose(
            root,
            root,
            Path::new(OUTPUT),
            Request {
                prefab: PREFAB,
                size: SIZE,
                times,
                bridge_id: Some("test"),
                gif,
            },
            reply.clone(),
        )
    }

    #[test]
    fn retains_ordered_independent_samples_and_releases_files() {
        let root = tempfile::tempdir().unwrap();
        let (mut times, mut reply) = capture(root.path());
        times[1] = 0.250125;
        reply["frames"][1]["t"] = json!(times[1]);
        let preview = compose(root.path(), &times, &reply, false).unwrap();
        let files: Vec<_> = preview.files().collect();
        assert_eq!(files.len(), SAMPLES + 1);
        assert_eq!(files[0], preview.sheet);
        assert!(files[2].ends_with("frame_001-0.250125s.png"));
        assert_eq!(preview.frames[2].seconds, 0.375);
        assert_eq!(preview.frames[2].particles, Some(6));
        assert!(files[3].ends_with("frame_002-0.375s.png"));
        assert_eq!(
            image::open(&files[3])
                .unwrap()
                .into_rgba8()
                .get_pixel(0, 0)
                .0,
            [52, 80, 160, 255]
        );
        drop(preview);
        assert!(files.iter().all(|file| !file.exists()));
        assert!(root
            .path()
            .join("Library/AgentBridge/shots/test_02.png")
            .is_file());
    }

    #[test]
    fn gif_keeps_all_eight_frames_and_a_tenth_of_a_second_per_frame() {
        use image::{codecs::gif::GifDecoder, AnimationDecoder};

        let root = tempfile::tempdir().unwrap();
        let (times, reply) = capture(root.path());
        let preview = compose(root.path(), &times, &reply, true).unwrap();
        let gif = preview.files().last().unwrap();
        assert!(preview.gif_error.is_none());
        assert!(gif.ends_with("preview.gif"));
        let decoder = GifDecoder::new(io::BufReader::new(File::open(gif).unwrap())).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), SAMPLES);
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(frame.delay().numer_denom_ms(), (100, 1));
            assert_eq!(
                frame.buffer().get_pixel(0, 0).0,
                [i as u8 * 26, 80, 160, 255]
            );
        }
    }

    #[test]
    fn overlapping_publications_keep_independent_frames_and_receipts() {
        let root = tempfile::tempdir().unwrap();
        let (times, reply) = capture(root.path());
        let mut other = reply.clone();
        for (i, frame) in other["frames"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let source = Path::new(frame["path"].as_str().unwrap());
            let path = source.with_file_name(format!("other_{i:02}.png"));
            image::RgbaImage::from_pixel(SIZE, SIZE, image::Rgba([80, i as u8, 250, 255]))
                .save(&path)
                .unwrap();
            frame["path"] = json!(path);
        }
        let relative = Path::new(".gamedev-studio/previews/adhoc/vfx/LanternBurst");
        let barrier = std::sync::Barrier::new(2);
        let run = |id, reply| {
            let capture = Capture::compose(
                root.path(),
                root.path(),
                relative,
                Request {
                    prefab: PREFAB,
                    size: SIZE,
                    times: &times,
                    bridge_id: Some(id),
                    gif: true,
                },
                reply,
            )
            .unwrap();
            assert!(capture
                .sheet
                .parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with('.'));
            barrier.wait();
            capture.publish().unwrap()
        };
        let (a, b) = std::thread::scope(|scope| {
            let first = scope.spawn(|| run("test", reply));
            let second = scope.spawn(|| run("other", other));
            (first.join().unwrap(), second.join().unwrap())
        });
        let path = |r: &Value, key: &str| PathBuf::from(r[key].as_str().unwrap());
        let first = path(&a["frames"][2], "path");
        let second = path(&b["frames"][2], "path");
        assert_ne!(first.parent(), second.parent());
        for (reaction, frame, pixel) in [
            (&a, first, [52, 80, 160, 255]),
            (&b, second, [80, 2, 250, 255]),
        ] {
            assert_eq!(
                image::open(&frame).unwrap().into_rgba8().get_pixel(0, 0).0,
                pixel
            );
            for key in ["sheet", "gif"] {
                let artifact = path(reaction, key);
                assert!(artifact.is_file());
                assert_eq!(artifact.parent(), frame.parent());
            }
        }
        assert_eq!(fs::read_dir(root.path().join(relative)).unwrap().count(), 2);
    }

    #[test]
    fn rejects_incomplete_substituted_malformed_or_stale_frames() {
        let root = tempfile::tempdir().unwrap();
        let (times, mut reply) = capture(root.path());
        let compose = |reply| compose(root.path(), &times, &reply, false);
        for (key, value) in [
            ("t", json!(0.15)),
            ("path", reply["frames"][1]["path"].clone()),
        ] {
            let mut altered = reply.clone();
            altered["frames"][0][key] = value;
            assert!(compose(altered).is_err());
        }
        let mut older = reply.clone();
        let earlier = root.path().join("Library/AgentBridge/shots/older_00.png");
        fs::copy(reply["frames"][0]["path"].as_str().unwrap(), &earlier).unwrap();
        older["frames"][0]["path"] = json!(earlier);
        assert!(compose(older).is_err());

        let mut incomplete = reply.clone();
        incomplete["frames"].as_array_mut().unwrap().pop();
        assert!(compose(incomplete).is_err());
        let mut wrong_prefab = reply.clone();
        wrong_prefab["prefab"] = json!("Assets/Other.prefab");
        assert!(compose(wrong_prefab).is_err());

        let outside = root.path().join("external.png");
        fs::copy(reply["frames"][0]["path"].as_str().unwrap(), &outside).unwrap();
        let mut substituted = reply.clone();
        substituted["frames"][0]["path"] = json!(outside);
        assert!(compose(substituted).is_err());

        let path = PathBuf::from(reply["frames"][0]["path"].as_str().unwrap());
        image::RgbaImage::new(SIZE + 1, SIZE).save(&path).unwrap();
        assert!(compose(reply.clone()).is_err());
        fs::write(&path, b"truncated").unwrap();
        assert!(compose(reply.take()).is_err());
        assert_eq!(fs::read_dir(root.path().join(OUTPUT)).unwrap().count(), 0);
    }
}
