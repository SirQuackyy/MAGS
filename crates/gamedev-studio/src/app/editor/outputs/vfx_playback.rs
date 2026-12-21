//! Playback of the verified frames that accompany a saved VFX contact sheet.
use super::*;
use crate::app::vfx::preview::{Player, Timeline};

const DECODED_BUDGET: usize = 64 * 1024 * 1024;

pub(super) struct Playback {
    pub(super) timeline: Timeline,
    pub(super) player: Player,
}

fn frames(files: &[Item], active: impl Fn() -> bool) -> Result<Vec<(Photo, Duration)>> {
    let mut remaining = DECODED_BUDGET;
    files.iter().map(|item| {
        ensure!(
            item.expected_sha.is_some() && item.extension() == "png",
            "Expected a recorded VFX sample"
        );
        let loaded = decode_bounded(item, &active, 16)
            .with_context(|| format!("Cannot play {}", item.name()))?;
        let photo = loaded.photo.context("Recorded VFX sample could not be decoded")?;
        let bytes = photo.image.as_bytes(0).context("Empty VFX sample")?.len();
        remaining = remaining.checked_sub(bytes).context("VFX samples exceed the 64 MiB playback budget")?;
        Ok((photo, Duration::ZERO))
    }).collect()
}

impl Browser {
    pub(super) fn saved_vfx_sheet(&self) -> bool {
        self.tool_set
            && self.saved_vfx_times.len() >= 2
            && self.files.first().zip(self.chosen.as_ref()).is_some_and(|(first, chosen)| first.same(chosen))
            && self.loaded.as_ref().is_some_and(|l| l.photo.is_some())
    }
}

impl StudioApp {
    pub(super) fn play_saved_vfx(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = OutputScope::capture(self).filter(|scope| scope.reviewing(self)) else { return };
        let b = &mut self.editor.outputs;
        if b.loading || b.vfx_loading || b.vfx_playback.is_some() || !b.saved_vfx_sheet() {
            return;
        }
        let times = b.saved_vfx_times.clone();
        let Some(timeline) = Timeline::new(times.iter().copied()) else { return };
        let Some(files) = b.files.get(1..=times.len()).map(<[Item]>::to_vec) else { return };
        let Some(current) = b.request.as_ref().map(Arc::downgrade) else { return };
        b.error = None;
        b.vfx_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let worker = current.clone();
            let result = cx.background_executor()
                .spawn(async move { frames(&files, || worker.strong_count() > 0) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !scope.reviewing(app) {
                    return;
                }
                let b = &mut app.editor.outputs;
                if !b.request.as_ref().is_some_and(|request| current.ptr_eq(&Arc::downgrade(request))) {
                    return;
                }
                b.vfx_loading = false;
                match result {
                    Ok(sequence) => {
                        b.reset();
                        let Some(loaded) = b.loaded.as_mut() else { return };
                        if let Some(photo) = loaded.photo.take().filter(|photo|
                            !b.reference.as_ref().is_some_and(|reference| Arc::ptr_eq(&photo.image, &reference.image))
                        ) {
                            cx.drop_image(photo.image, None);
                        }
                        loaded.sequence = sequence;
                        loaded.times = times;
                        let mut player = Player::default();
                        player.start(Instant::now());
                        b.vfx_playback = Some(Playback { timeline, player });
                        b.frame = 0;
                        b.advance(0);
                    }
                    Err(error) => b.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        }).detach();
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app) fn lab_vfx_playback(&self) -> Option<(usize, f64, f64, bool, [u8; 32])> {
        let b = &self.editor.outputs;
        let playback = b.vfx_playback.as_ref()?;
        let loaded = b.loaded.as_ref()?;
        let rgba = loaded.photo.as_ref()?.image.as_bytes(0)?;
        Some((
            b.frame,
            *loaded.times.get(b.frame)?,
            playback.player.rate(),
            playback.player.playing(),
            Sha256::digest(rgba).into(),
        ))
    }

    pub(in crate::app) fn lab_vfx_playback_rejected(&self) -> bool {
        let b = &self.editor.outputs;
        b.saved_vfx_sheet() && !b.vfx_loading && b.vfx_playback.is_none()
            && b.error.as_ref().is_some_and(|error| error.contains("Recorded capture file changed"))
    }
}
