//! Asset Forge → **Image → 3D model**: options for the 3D agent's `model_from_image` tool
//! (Tripo 3D + Blender clean-up), the fully specified request, and the live job list —
//! stages, progress, turntable, cost and the review link — read from db meta
//! (`studio_core::img3d`), where the tool records every stage.

use super::StudioApp;
use crate::widgets::{button, chip, section, theme::*};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, PathPromptOptions, SharedString};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use studio_core::blueprint::AssetKind;
use studio_core::db::{Db, ReviewItem};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::img3d::{self, Job, StageState};

/// What the user picked in the Image → 3D options.
#[derive(Debug, Clone, PartialEq)]
pub struct Img3dOptions {
    pub kind: &'static str,
    pub style: &'static str,
    /// Metres; `None` keeps Tripo's real-world auto size.
    pub height: Option<f32>,
    pub texture_quality: &'static str,
    pub lods: bool,
}

impl Default for Img3dOptions {
    fn default() -> Self {
        Self { kind: "prop", style: "realistic", height: Some(1.0), texture_quality: "standard", lods: false }
    }
}

pub const KINDS: &[(&str, &str)] = &[("prop", "Prop · 3k tris"), ("character", "Character · 20k"), ("hero", "Hero · 50k"), ("environment", "Environment piece · 10k")];
pub const STYLES: &[(&str, &str)] = &[("realistic", "Realistic"), ("stylized", "Stylized"), ("lowpoly", "Low-poly (clean topology)")];
pub const HEIGHTS: &[(Option<f32>, &str)] = &[(Some(0.3), "0.3 m"), (Some(1.0), "1 m"), (Some(1.8), "1.8 m (human)"), (Some(4.0), "4 m"), (None, "Auto size")];
pub const QUALITIES: &[(&str, &str)] = &[("fast", "Fast"), ("standard", "Standard"), ("detailed", "Detailed"), ("extreme", "8K (extra cost)")];

/// The request for the 3D agent (prompt + routing labels).
pub fn build_img3d_prompt(name: &str, desc: &str, o: &Img3dOptions) -> (String, Vec<String>) {
    let (budget, tier, tex) = match o.kind {
        "character" => (20_000, "character", 2048),
        "hero" => (50_000, "hero", 4096),
        "environment" => (10_000, "environment", 2048),
        _ => (3_000, "prop", 1024),
    };
    let height = o.height.map(|h| format!(", targetHeight {h}")).unwrap_or_default();
    let lods = if o.lods { ", lods true" } else { "" };
    let body = format!(
        "Turn the attached reference image into a game-ready 3D model: **{name}**. {desc}\n\
         Call model_from_image with image = the first reference image path below, name \"{name}\", kind \"{tier}\", style \"{style}\", textureQuality \"{q}\"{height}{lods}, submit true and the blueprint asset id for this model. \
         It generates the mesh with Tripo 3D (paid, TRIPO_API_KEY — the cost is reported), cleans it up in Blender (scale, bottom-centre pivot, ≤ {budget} tris, UVs, SM_/M_ names), audits it (tier {tier}, textures ≤ {tex}²) and renders a turntable. \
         Look at the turntable first: if the result is clearly wrong (missing parts, wrong proportions), regenerate once with geometryQuality \"detailed\" or fix it with model_postprocess / blender_batch before submitting. Do not generate more than twice without asking.",
        style = o.style,
        q = o.texture_quality,
    );
    (body, vec!["art".to_string()])
}

#[derive(Default)]
pub struct Img3dUi {
    pub opts: Img3dOptions,
    jobs: Vec<Job>,
    last: Option<Instant>,
    owner: Option<Weak<Studio>>,
}

fn job_submission(db: &Db, shown: &Job) -> Option<ReviewItem> {
    let current: Job = serde_json::from_str(&db.meta_get(&shown.key()).ok()??).ok()?;
    let model = shown.outputs.model.as_deref()?;
    let id = shown.review_id?;
    if current.id != shown.id || current.idea != shown.idea
        || current.review_id != Some(id) || current.outputs.model.as_deref() != Some(model)
    {
        return None;
    }
    db.review_item(id).ok()?.filter(|review| {
        review.kind == AssetKind::Model && review.idea_id == shown.idea && review.path == model
    })
}

fn stage_icon(s: &StageState) -> (&'static str, u32) {
    match s {
        StageState::Done => ("✓", OK),
        StageState::Running => ("●", WARN),
        StageState::Failed { .. } => ("✗", ERR),
        StageState::Skipped => ("–", MUTED),
        StageState::Pending => ("○", MUTED),
    }
}

/// `width` px progress bar.
fn progress_bar(frac: f32, color: u32, width: f32) -> Div {
    div().w(px(width)).h(px(6.)).rounded_sm().bg(rgb(BORDER)).child(div().h_full().rounded_sm().bg(rgb(color)).w(px((width * frac.clamp(0.0, 1.0)).max(2.0))))
}

impl StudioApp {
    fn refresh_img3d_jobs(&mut self, force: bool) {
        let Some(studio) = self.backend.studio() else {
            self.img3d.owner = None;
            self.img3d.last = None;
            self.img3d.jobs.clear();
            return;
        };
        let owner = Arc::downgrade(&studio);
        if !force && self.img3d.owner.as_ref().is_some_and(|old| old.ptr_eq(&owner))
            && self.img3d.last.is_some_and(|t| t.elapsed() < Duration::from_millis(1500))
        {
            return;
        }
        self.img3d.owner = Some(owner);
        self.img3d.last = Some(Instant::now());
        self.img3d.jobs = img3d::load_all(&studio.db).unwrap_or_default();
    }

    /// Options shown when the Forge kind is "Image → 3D model".
    pub(super) fn img3d_options(&mut self, cx: &mut Context<Self>) -> Div {
        let o = self.img3d.opts.clone();
        let row = |label: &str| div().flex().flex_wrap().items_center().gap_1().child(div().w(px(110.)).text_xs().text_color(rgb(MUTED)).child(label.to_string()));
        let mut kinds = row("Asset kind");
        for (k, label) in KINDS.iter().copied() {
            kinds = kinds.child(button(SharedString::from(format!("i3-k-{k}")), label, if o.kind == k { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.img3d.opts.kind = k;
                this.img3d.opts.lods = k == "environment";
                cx.notify();
            })));
        }
        let mut styles = row("Style");
        for (k, label) in STYLES.iter().copied() {
            styles = styles.child(button(SharedString::from(format!("i3-s-{k}")), label, if o.style == k { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.img3d.opts.style = k;
                cx.notify();
            })));
        }
        let mut heights = row("Height");
        for (i, (h, label)) in HEIGHTS.iter().copied().enumerate() {
            heights = heights.child(button(("i3-h", i as u64), label, if o.height == h { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.img3d.opts.height = h;
                cx.notify();
            })));
        }
        let mut quality = row("Textures");
        for (k, label) in QUALITIES.iter().copied() {
            quality = quality.child(button(SharedString::from(format!("i3-q-{k}")), label, if o.texture_quality == k { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.img3d.opts.texture_quality = k;
                cx.notify();
            })));
        }
        quality = quality.child(button("i3-lods", if o.lods { "● LODs" } else { "○ LODs" }, if o.lods { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
            this.img3d.opts.lods = !this.img3d.opts.lods;
            cx.notify();
        })));
        let has_image = self.attachments.iter().any(|p| matches!(studio_media::library::ext_lower(p).as_str(), "png" | "jpg" | "jpeg" | "webp"));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("IMAGE → 3D OPTIONS"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("The 3D agent sends the first reference image to Tripo 3D (paid; needs TRIPO_API_KEY in Toolchain → Secrets), then cleans the mesh up in Blender and audits it. Best input: one object, plain background, three-quarter view."))
            .child(kinds)
            .child(styles)
            .child(heights)
            .child(quality)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(button("i3-pick", "Pick image…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.img3d_pick_image(cx))))
                    .child(chip(if has_image { "✓ reference image attached" } else { "no image yet — pick one or drop it on the window" }, if has_image { OK } else { WARN })),
            )
    }

    fn img3d_pick_image(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select a concept image (PNG/JPG/WebP)".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    for p in paths {
                        if !app.attachments.contains(&p) {
                            app.attachments.insert(0, p);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `true` when the request may go out (an image is attached), logging why not otherwise.
    pub(super) fn img3d_ready(&mut self) -> bool {
        let ok = self.attachments.iter().any(|p| matches!(studio_media::library::ext_lower(p).as_str(), "png" | "jpg" | "jpeg" | "webp"));
        if !ok {
            self.backend.log(Level::Warn, "img3d", "attach a concept image first (Pick image… or drop it onto the window)");
        }
        ok
    }

    /// Live list of Image → 3D jobs (all features), newest first.
    pub(super) fn img3d_jobs(&mut self, cx: &mut Context<Self>) -> Div {
        self.refresh_img3d_jobs(false);
        let jobs = self.img3d.jobs.clone();
        let mut list = div().flex().flex_col().gap_1().child(section("IMAGE → 3D JOBS"));
        if jobs.is_empty() {
            return list.child(div().text_xs().text_color(rgb(MUTED)).child("None yet. Pick “Image → 3D model” above, attach an image and press Generate."));
        }
        for (i, j) in jobs.iter().take(8).enumerate() {
            let failed = j.failed().is_some();
            let color = if failed { ERR } else if j.is_finished() { OK } else { ACCENT };
            let mut stages = div().flex().flex_wrap().gap_1();
            for r in &j.stages {
                let (icon, c) = stage_icon(&r.state);
                stages = stages.child(chip(format!("{icon} {}", r.stage.label()), c));
            }
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .rounded_md()
                .bg(rgb(PANEL))
                .child(div().flex().items_center().gap_2().child(div().text_sm().text_color(rgb(TEXT)).child(j.summary())).child(progress_bar(j.progress(), color, 160.)))
                .child(stages);
            if let Some((_, msg)) = j.failed() {
                card = card.child(div().text_xs().text_color(rgb(ERR)).child(msg.to_string()));
            }
            let mut media = div().flex().gap_2();
            if let Some(t) = j.outputs.thumbnails.first() {
                media = media.child(div().rounded_md().overflow_hidden().child(img(std::path::PathBuf::from(t)).h(px(150.)).max_w(px(460.))));
            } else if let (Some(p), Some(s)) = (j.outputs.preview_image.as_ref(), self.backend.studio()) {
                let path = s.paths.root.join(p);
                if path.is_file() {
                    media = media.child(div().rounded_md().overflow_hidden().child(img(path).h(px(150.))));
                }
            }
            card = card.child(media);
            let mut actions = div().flex().gap_1();
            if let Some(m) = &j.outputs.model {
                let files = std::iter::once(std::path::PathBuf::from(m)).chain(j.outputs.thumbnails.iter().map(std::path::PathBuf::from)).collect::<Vec<_>>();
                actions = actions.child(chip(m.clone(), MUTED)).when(self.editor_visible(), |d| d.child(button(("inspect-model", i as u64), "Inspect 3D", ACCENT)
                    .on_click(cx.listener(self.tool_result_click(files, "Image to 3D")))));
            }
            let owner = self.img3d.owner.clone();
            if j.review_id.is_some() {
                let shown = j.clone();
                let owner = owner.clone();
                let tab = self.tab;
                actions = actions.child(button(("i3-rv", i as u64), "Open review", OK).on_click(cx.listener(move |this, _, _, cx| {
                    let Some(studio) = this.backend.studio() else { return };
                    if this.tab != tab || !owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&studio))) {
                        return;
                    }
                    if let Some(review) = job_submission(&studio.db, &shown) {
                        this.inspect_submission(review, cx);
                    } else {
                        this.backend.log(Level::Warn, "img3d", "This job no longer points to the same review. Refresh the job list.");
                        this.refresh_img3d_jobs(true);
                        cx.notify();
                    }
                })));
            }
            let key = j.clone();
            actions = actions.child(button(("i3-rm", i as u64), "Remove from list", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = this.backend.studio().filter(|studio| {
                    owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(studio)))
                }) {
                    let _ = img3d::delete(&s.db, &key);
                }
                this.refresh_img3d_jobs(true);
                cx.notify();
            })));
            list = list.child(card.child(actions));
        }
        // keep the list live while something runs
        if jobs.iter().any(|j| !j.is_finished() && j.failed().is_none()) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::{router::{classify, TaskKind}, Role};

    #[test]
    fn job_review_resolves_the_recorded_worktree_and_refuses_a_stale_job_link() {
        let root = tempfile::tempdir().unwrap();
        let db = Db::open_in_memory().unwrap();
        let path = "_Staging/pier/models/lamp.glb";
        let file = root.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"linked model fixture").unwrap();
        let hash = studio_core::review::sha256_file(&file).unwrap();
        let id = db.insert_review_item(
            "pier", None, AssetKind::Model, Role::Modeling3d, root.path(), path,
            &serde_json::json!({}), true, "", &[], &hash,
        ).unwrap();
        let mut job = Job::new("lamp-job", "pier", "Lamp", "ref.png", serde_json::json!({}), true, 1);
        job.review_id = Some(id);
        job.outputs.model = Some(path.into());
        img3d::save(&db, &job).unwrap();
        let result = job_submission(&db, &job).unwrap();
        assert_eq!(result.worktree, root.path());
        assert_eq!(result.sha256, hash);

        let shown = job.clone();
        job.outputs.model = Some("_Staging/pier/models/other.glb".into());
        img3d::save(&db, &job).unwrap();
        assert!(job_submission(&db, &shown).is_none());
        assert!(job_submission(&db, &job).is_none());
        img3d::delete(&db, &job).unwrap();
        assert!(job_submission(&db, &shown).is_none());
    }

    #[test]
    fn prompt_routes_to_the_3d_agent_with_the_options() {
        let o = Img3dOptions { kind: "character", style: "lowpoly", height: Some(1.8), texture_quality: "detailed", lods: true };
        let (p, l) = build_img3d_prompt("Forest Ranger", "hooded archer", &o);
        assert!(p.contains("model_from_image") && p.contains("kind \"character\"") && p.contains("style \"lowpoly\"") && p.contains("targetHeight 1.8") && p.contains("lods true") && p.contains("≤ 20000 tris"));
        assert!(p.contains("submit true"));
        let c = classify(&p, &l);
        assert_eq!(c.kind, TaskKind::AssetOnly, "{c:?}");
        assert!(c.roles.contains(&studio_core::Role::Modeling3d), "{c:?}");
        let (p, _) = build_img3d_prompt("Crate", "", &Img3dOptions { height: None, ..Default::default() });
        assert!(!p.contains("targetHeight") && p.contains("≤ 3000 tris"));
    }
}
