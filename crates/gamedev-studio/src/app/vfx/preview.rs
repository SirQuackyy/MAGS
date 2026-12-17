use anyhow::{ensure, Context, Result};
use image::{
    codecs::gif::{GifEncoder, Repeat},
    Delay, Frame as ImageFrame,
};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(super) const SAMPLES: usize = 8;
pub(super) const SIZE: u32 = 256;
const MAX_FRAME_BYTES: u64 = 2 * 1024 * 1024;

pub(super) struct Frame {
    path: PathBuf,
    pub(super) seconds: f64,
    pub(super) particles: u64,
}

pub(super) struct Preview {
    _directory: tempfile::TempDir,
    pub(super) prefab: String,
    pub(super) source: &'static str,
    pub(super) sheet: PathBuf,
    pub(super) frames: Vec<Frame>,
    gif: Option<PathBuf>,
    pub(super) gif_error: Option<String>,
}

impl Preview {
    pub(super) fn files(&self) -> impl Iterator<Item = PathBuf> + '_ {
        std::iter::once(&self.sheet)
            .chain(self.frames.iter().map(|frame| &frame.path))
            .chain(&self.gif)
            .cloned()
    }

    pub(super) fn compose(
        root: &Path,
        prefab: String,
        times: &[f64],
        reply: Value,
        with_gif: bool,
    ) -> Result<Self> {
        ensure!(
            reply["prefab"].as_str() == Some(&prefab)
                && reply["size"].as_u64() == Some(SIZE.into()),
            "Unexpected VFX preview prefab or resolution"
        );
        let samples = reply["frames"].as_array().context("No Unity VFX frames")?;
        ensure!(
            samples.len() == times.len() && samples.len() == SAMPLES,
            "Incomplete Unity VFX preview"
        );

        let shots = root.join("Library/AgentBridge/shots").canonicalize()?;
        ensure!(
            shots.starts_with(root.canonicalize()?),
            "VFX capture directory escapes the project"
        );
        let folder = super::studio_dir(root);
        fs::create_dir_all(&folder)?;
        let directory = tempfile::Builder::new()
            .prefix("capture-")
            .tempdir_in(folder)?;
        let mut frames = Vec::with_capacity(samples.len());
        let mut seen = HashSet::new();
        for (index, (sample, expected)) in samples.iter().zip(times).enumerate() {
            let seconds = sample["t"].as_f64().context("Missing VFX frame time")?;
            ensure!(
                (seconds - expected.clamp(0., 60.)).abs() < 0.001,
                "Unexpected VFX frame time"
            );
            let particles = sample["particles"]
                .as_u64()
                .context("Missing VFX particle count")?;
            let source = Path::new(sample["path"].as_str().context("Missing VFX frame path")?)
                .canonicalize()?;
            ensure!(
                source.parent() == Some(&shots)
                    && source.extension().is_some_and(|ext| ext == "png")
                    && seen.insert(source.clone()),
                "Unexpected or duplicate VFX capture file"
            );
            let frame_name = format!("frame_{index:03}-{seconds:.3}s.png");
            let path = directory.path().join(frame_name);
            copy_png(&source, &path)?;
            frames.push(Frame {
                path,
                seconds,
                particles,
            });
        }
        let paths: Vec<_> = frames.iter().map(|frame| frame.path.clone()).collect();
        let sheet = directory.path().join("contact-sheet.png");
        studio_media::contact_sheet::compose_verified(&paths, 4, 1200, &sheet)?;
        let mut capture = Self {
            _directory: directory,
            prefab,
            source: "Unity VFX preview",
            sheet,
            frames,
            gif: None,
            gif_error: None,
        };
        if with_gif {
            match create_gif(capture._directory.path(), &paths) {
                Ok(gif) => capture.gif = Some(gif),
                Err(error) => capture.gif_error = Some(format!("{error:#}")),
            }
        }
        Ok(capture)
    }
}

fn copy_png(source: &Path, destination: &Path) -> Result<()> {
    ensure!(source.is_file(), "VFX capture is not a regular file");
    let mut input = File::open(source)?;
    let mut header = [0; 24];
    input.read_exact(&mut header)?;
    ensure!(
        header[..8] == *b"\x89PNG\r\n\x1a\n"
            && header[12..16] == *b"IHDR"
            && header[16..20] == SIZE.to_be_bytes()
            && header[20..24] == SIZE.to_be_bytes(),
        "Unity VFX frame is not a PNG at the requested resolution"
    );
    use io::Write as _;
    let mut output = File::create(destination)?;
    output.write_all(&header)?;
    let max_remaining = MAX_FRAME_BYTES - header.len() as u64;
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

    #[test]
    fn retains_ordered_independent_samples_and_releases_files() {
        let root = tempfile::tempdir().unwrap();
        let (times, reply) = capture(root.path());
        let preview = Preview::compose(root.path(), PREFAB.into(), &times, reply, false).unwrap();
        let files: Vec<_> = preview.files().collect();
        assert_eq!(files.len(), SAMPLES + 1);
        assert_eq!(files[0], preview.sheet);
        assert_eq!(preview.frames[2].seconds, 0.375);
        assert_eq!(preview.frames[2].particles, 6);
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
        let preview = Preview::compose(root.path(), PREFAB.into(), &times, reply, true).unwrap();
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
    fn rejects_incomplete_substituted_malformed_or_stale_frames() {
        let root = tempfile::tempdir().unwrap();
        let (times, mut reply) = capture(root.path());
        let compose = |reply| Preview::compose(root.path(), PREFAB.into(), &times, reply, false);
        for (key, value) in [
            ("t", json!(0.15)),
            ("path", reply["frames"][1]["path"].clone()),
        ] {
            let mut altered = reply.clone();
            altered["frames"][0][key] = value;
            assert!(compose(altered).is_err());
        }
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
        assert_eq!(
            fs::read_dir(super::super::studio_dir(root.path()))
                .unwrap()
                .count(),
            0
        );
    }
}
