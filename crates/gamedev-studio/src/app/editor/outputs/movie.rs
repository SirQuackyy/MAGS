//! Decode only a private copy of the bytes used for the submission digest.
//! No URLs, external tracks, process launches or writes in the project.
use super::*;
use std::ffi::{c_char, c_void, CString};
use std::io::Write;
use std::ptr::NonNull;

extern "C" {
    fn mags_movie_open(path: *const c_char, duration: *mut f64) -> *mut c_void;
    fn mags_movie_sample(
        handle: *mut c_void,
        seconds: f64,
        pixels: *mut u8,
        capacity: usize,
        width: *mut usize,
        height: *mut usize,
        actual: *mut f64,
    ) -> i32;
    fn mags_movie_close(handle: *mut c_void);
}
struct Decoder(NonNull<c_void>);
impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: this is the single owning handle returned by mags_movie_open.
        unsafe { mags_movie_close(self.0.as_ptr()) }
    }
}
const MAX_SAMPLES: usize = 32;
const FRAME_BYTES: usize = 720 * 450 * 4;
static DECODE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn extract(
    item: &Item,
    loaded: &mut Loaded,
    file: &mut std::fs::File,
    active: impl Fn() -> bool,
) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    // Do not allow concurrent rapid selection to queue multiple full clip buffers.
    let _guard = DECODE.lock().unwrap_or_else(|e| e.into_inner());
    ensure!(active(), "Selection changed");
    file.seek(SeekFrom::Start(0))?;
    let mut head = [0; 12];
    file.read_exact(&mut head)?;
    ensure!(&head[4..8] == b"ftyp", "Unsupported movie container");
    let mut snap = tempfile::Builder::new()
        .suffix(if item.extension() == "mp4" {
            ".mp4"
        } else {
            ".mov"
        })
        .tempfile()?;
    file.rewind()?;
    let mut digest = Sha256::new();
    let mut buf = [0; 65536];
    let mut remaining = loaded.bytes;
    while remaining > 0 {
        ensure!(active(), "Selection changed");
        let n = file.read(&mut buf)?;
        ensure!(
            n != 0 && n as u64 <= remaining,
            "Movie changed while reading"
        );
        digest.update(&buf[..n]);
        snap.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    ensure!(
        file.read(&mut buf)? == 0
            && digest
                .finalize()
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect::<String>()
                == loaded.sha,
        "Movie changed while reading"
    );
    snap.flush()?;
    let path = CString::new(
        snap.path()
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid temporary path"))?,
    )?;
    let mut seconds = 0.0;
    // SAFETY: the NUL-terminated local path and out parameter are live for this call.
    let raw = unsafe { mags_movie_open(path.as_ptr(), &mut seconds) };
    let decoder =
        Decoder(NonNull::new(raw).ok_or_else(|| anyhow::anyhow!("Unsupported local movie"))?);
    ensure!(
        seconds.is_finite() && seconds > 0.0 && seconds <= 86400.0,
        "Invalid movie duration"
    );
    let count = ((seconds * 8.).ceil() as usize).clamp(1, MAX_SAMPLES);
    let interval = seconds / count as f64;
    let delay = Duration::from_secs_f64(interval.clamp(0.125, 1.0));
    for i in 0..count {
        ensure!(active(), "Selection changed");
        let (mut w, mut h, mut actual) = (0, 0, 0.);
        let mut pixels = vec![0_u8; FRAME_BYTES];
        // SAFETY: the decoder is owned locally. The callee checks this buffer's
        // capacity before drawing BGRA pixels and retains no borrowed pointers.
        let ok = unsafe {
            mags_movie_sample(
                decoder.0.as_ptr(),
                i as f64 * interval,
                pixels.as_mut_ptr(),
                pixels.len(),
                &mut w,
                &mut h,
                &mut actual,
            )
        };
        if ok != 1 || !(1..=720).contains(&w) || !(1..=450).contains(&h) || !actual.is_finite() {
            continue;
        }
        if loaded.times.last().is_some_and(|prev| actual <= *prev) {
            continue;
        }
        pixels.truncate(4 * w * h);
        let rgba = image::RgbaImage::from_raw(w as u32, h as u32, pixels)
            .ok_or_else(|| anyhow::anyhow!("Invalid video frame"))?;
        let photo = Photo {
            edges: None,
            source: super::PixelSource::MovieSample,
            image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
            width: w as u32,
            height: h as u32,
            name: format!("{}   {actual:.2}s", item.name()),
            alpha: false,
        };
        loaded.times.push(actual);
        loaded.sequence.push((photo, delay));
    }
    loaded.photo = Some(
        loaded
            .sequence
            .first()
            .ok_or_else(|| anyhow::anyhow!("No readable movie frames"))?
            .0
            .clone(),
    );
    loaded.caption = Some(format!(
        "{seconds:.2} s clip  ·  Select a moment\nTiming and color may differ in game."
    ));
    Ok(())
}
