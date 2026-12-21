//! Compare saved and staged recordings on one time scale without starting audition.
use super::*;
use gpui::{Div, px, relative};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use studio_media::audio::peaks::{Peaks, pcm16};

use studio_core::dubbing::WAVEFORM_MAX_BYTES;
const STAGED_CHANGED: &str = "The pending take changed. Read saved Dialogue to reload it.";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Take {
    origin: Origin,
    line: String,
    locale: String,
    source: Option<String>,
    localized: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
enum Origin {
    Matrix { staged: bool },
    Staged { recipe: String, created_ms: i64 },
}

impl Take {
    pub(super) fn new(row: &dubbing::Row, cell: &dubbing::Cell) -> Self {
        Self {
            origin: Origin::Matrix {
                staged: matches!(cell.status, dubbing::CellStatus::NeedsReview),
            },
            line: row.line_id.clone(),
            locale: cell.locale.clone(),
            source: row.source_clip.clone(),
            localized: cell.path.clone(),
        }
    }

    pub(super) fn staged(item: &dubbing::PendingDub) -> Self {
        Self {
            origin: Origin::Staged {
                recipe: item.hash.clone(),
                created_ms: item.created_ms,
            },
            line: item.line_id.clone(),
            locale: item.locale.clone(),
            source: (!item.source_clip.is_empty()).then(|| item.source_clip.clone()),
            localized: Some(item.staged.clone()),
        }
    }

    fn pending(&self, pending: &DubPending) -> bool {
        pending.items.iter().any(|item| {
            item.line_id == self.line && item.locale == self.locale && Self::staged(item) == *self
        })
    }

    fn current(&self, ui: &DubUi) -> bool {
        if let Origin::Staged { .. } = self.origin {
            return self.pending(&ui.pending);
        }
        ui.selected_line
            .as_ref()
            .is_some_and(|(line, locale)| line == &self.line && locale == &self.locale)
            && ui.matrix.as_ref().is_some_and(|matrix| {
                matrix
                    .rows
                    .iter()
                    .find(|row| row.line_id == self.line)
                    .is_some_and(|row| {
                        row.cells.iter().any(|cell| Take::new(row, cell) == *self)
                    })
            })
    }

    fn compare(&self, root: &Path) -> [Sample; 2] {
        let current = || match self.origin {
            Origin::Matrix { .. } => true,
            Origin::Staged { .. } => self.pending(&DubPending::load(root)),
        };
        if !current() {
            return [Err(STAGED_CHANGED), Err(STAGED_CHANGED)];
        }
        let samples = [
            read(root, self.source.as_deref()),
            read(root, self.localized.as_deref()),
        ];
        if current() {
            samples
        } else {
            [Err(STAGED_CHANGED), Err(STAGED_CHANGED)]
        }
    }
}

struct Recording {
    peaks: Peaks,
    hash: String,
}
type Sample = Result<Recording, &'static str>;

pub(super) struct Comparison {
    take: Take,
    request: Arc<()>,
    samples: Option<[Sample; 2]>,
}

impl Comparison {
    pub(super) fn reviewed_digest(&self, item: &dubbing::PendingDub) -> Option<String> {
        if self.take != Take::staged(item) {
            return None;
        }
        let [_, localized] = self.samples.as_ref()?;
        Some(localized.as_ref().ok()?.hash.clone())
    }
}

fn read(root: &Path, path: Option<&str>) -> Sample {
    let path = path.ok_or("No recording")?;
    let (file, rel) = studio_core::guard::resolve_in_root(root, path)
        .map_err(|_| "Recording is outside the project")?;
    if !Path::new(&rel)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
    {
        return Err("Waveform requires a PCM16 WAV");
    }
    let size = file.metadata().map_err(|_| "Missing recording")?;
    if !size.is_file() || size.len() > WAVEFORM_MAX_BYTES {
        return Err("Waveform requires a file up to 8 MiB");
    }
    let mut bytes = Vec::with_capacity(size.len() as usize);
    let mut handle = File::open(&file).map_err(|_| "Could not open recording")?;
    let opened = handle
        .metadata()
        .map_err(|_| "Could not inspect recording")?;
    if !opened.is_file()
        || opened.len() != size.len()
        || opened.modified().ok() != size.modified().ok()
    {
        return Err("Recording changed before the read");
    }
    (&mut handle)
        .take(WAVEFORM_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read recording")?;
    let after = handle
        .metadata()
        .map_err(|_| "Could not recheck recording")?;
    if bytes.len() as u64 != size.len()
        || after.len() != size.len()
        || after.modified().ok() != size.modified().ok()
    {
        return Err("Recording changed during the read");
    }
    if studio_core::gitops::inspection::lfs_pointer(&bytes).is_some() {
        return Err("Restore this LFS recording in Workspace");
    }
    Ok(Recording {
        peaks: pcm16(&bytes, 64).map_err(|_| "Waveform requires a nonempty PCM16 WAV")?,
        hash: studio_core::golden::sha256_hex(&bytes),
    })
}

fn lane(title: &'static str, sample: &Sample, seconds: f64, color: u32) -> Div {
    let card = div().flex().flex_col().gap_1().child(title);
    let recording = match sample {
        Ok(recording) => recording,
        Err(reason) => return card.child(div().text_color(rgb(MUTED)).child(*reason)),
    };
    let peaks = &recording.peaks;
    card.child(div().text_color(rgb(MUTED)).child(format!(
        "{:.3} s · {} Hz · SHA-256 {}",
        peaks.duration,
        peaks.sample_rate,
        &recording.hash[..12]
    )))
    .child(
        div().w_full().h(px(30.)).bg(rgb(BG)).child(
            div()
                .w(relative((peaks.duration / seconds) as f32))
                .h_full()
                .flex()
                .items_center()
                .overflow_hidden()
                .children(peaks.envelope.iter().map(move |peak| {
                    div()
                        .flex_1()
                        .h(px(1. + 27. * *peak))
                        .bg(rgb(color))
                        .border_r_1()
                        .border_color(rgb(BG))
                })),
        ),
    )
}

impl StudioApp {
    pub(super) fn dub_waveforms(&self, take: Take, id: SharedString, cx: &Context<Self>) -> Div {
        let current = self
            .dub_ui
            .waveforms
            .as_ref()
            .filter(|view| view.take == take);
        let loading = current.is_some_and(|view| view.samples.is_none());
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .text_color(rgb(TEXT));
        if take.source.is_none() && take.localized.is_none() {
            return panel;
        }
        if loading {
            return panel.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Reading recordings…"),
            );
        }
        let action = if current.is_some() {
            "Refresh waveforms"
        } else {
            match take.origin {
                Origin::Matrix { staged: false } => "Compare waveforms",
                Origin::Matrix { staged: true } => "Compare staged file",
                Origin::Staged { .. } => "Compare staged take",
            }
        };
        if let Some([source, localized]) = current.and_then(|view| view.samples.as_ref()) {
            let length = |sample: &Sample| sample.as_ref().map_or(0., |s| s.peaks.duration);
            let seconds = length(source).max(length(localized));
            let (snapshot, translation) = match take.origin {
                Origin::Matrix { staged: false } => ("Saved recording snapshots", "Localized waveform"),
                Origin::Matrix { staged: true } => ("Staged file", "Staged dub waveform"),
                Origin::Staged { .. } => ("Staged recording snapshots", "Staged dub waveform"),
            };
            panel = if matches!(localized, Err(reason) if *reason == STAGED_CHANGED) {
                panel.child(div().text_color(rgb(WARN)).child(STAGED_CHANGED))
            } else {
                panel
                    .child(div().text_color(rgb(MUTED)).child(if seconds > 0. {
                        format!("{snapshot} · shared time scale 0–{seconds:.3} s")
                    } else {
                        format!("{snapshot} · no waveforms available")
                    }))
                    .child(lane("Source waveform", source, seconds, ACCENT))
                    .child(lane(translation, localized, seconds, OK))
            };
        }
        panel.child(div().child(button(id, action, MUTED).on_click(cx.listener(
            move |app, _, w, cx| {
                if w.is_window_active()
                    && app.tab == super::super::Tab::Localization
                    && (!app.editor_visible() || app.editor_unobstructed())
                {
                    app.load_dub_waveforms(take.clone(), cx);
                }
            },
        ))))
    }

    fn load_dub_waveforms(&mut self, take: Take, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let owner = Arc::downgrade(&studio);
        let ui = &mut self.dub_ui;
        if !ui.owner.as_ref().is_some_and(|old| old.ptr_eq(&owner))
            || !take.current(ui)
            || ui
                .waveforms
                .as_ref()
                .is_some_and(|view| view.take == take && view.samples.is_none())
        {
            return;
        }
        let request = Arc::new(());
        let expected = Arc::downgrade(&request);
        let root = studio.paths.root.clone();
        let reading = take.clone();
        ui.waveforms = Some(Comparison {
            take: take.clone(),
            request,
            samples: None,
        });
        self.run_bg(
            "dubbing waveforms",
            async move {
                Ok(tokio::task::spawn_blocking(move || reading.compare(&root))
                    .await
                    .unwrap_or_else(|_| {
                        [
                            Err("Waveform preview was interrupted"),
                            Err("Waveform preview was interrupted"),
                        ]
                    }))
            },
            cx,
            move |app, samples| {
                if !app
                    .backend
                    .studio()
                    .is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
                {
                    return;
                }
                let ui = &mut app.dub_ui;
                let still_current = take.current(ui);
                if let Some(view) = ui
                    .waveforms
                    .as_mut()
                    .filter(|view| expected.ptr_eq(&Arc::downgrade(&view.request)))
                {
                    if still_current {
                        view.samples = Some(samples);
                    } else {
                        ui.waveforms = None;
                    }
                }
            },
        );
        cx.notify();
    }
}
