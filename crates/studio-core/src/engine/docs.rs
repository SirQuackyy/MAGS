//! Living design doc + project knowledge base — the [`Studio`] side of [`crate::gdd`] and
//! [`crate::knowledge`].
//!
//! Hooks (one line each in `engine.rs`): blueprint ready → link its `gddSections`; Tier-1
//! decision → ADR (approval / rejection); merge into the user's branch → linked sections become
//! *possibly stale*, the feature's ADR becomes *Implemented*, the conventions counter ticks;
//! `remember: …` prompts → a "Noted" ADR; a 60 s poller proposes a CONVENTIONS.md update every
//! N merges. Every doc the studio writes is committed on its own (only that path) when
//! `[knowledge] commit_docs` is on, so a later "Merge into my project" never sees a dirty tree.

use super::Studio;
use crate::blueprint::GateDecision;
use crate::events::Level;
use crate::gdd::{self, Finding, FindingStatus, GddDoc, Link, LinkKind, Suggestion};
use crate::knowledge::{self as kb, Answer, Hit, KbDoc, Kind, KnowledgeSettings, MergeNote, Proposal, RefreshStats};
use crate::roles::Role;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

static CHECKING: AtomicBool = AtomicBool::new(false);
static DISTILLING: AtomicBool = AtomicBool::new(false);
static ASKING: AtomicBool = AtomicBool::new(false);

const DISTILL_COUNTER: &str = "kb:merges-since-distill";

struct Flag(&'static AtomicBool);

impl Flag {
    fn take(f: &'static AtomicBool, what: &str) -> Result<Self> {
        if f.swap(true, Ordering::SeqCst) {
            bail!("{what} is already running");
        }
        Ok(Flag(f))
    }
}

impl Drop for Flag {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Background jobs currently running (for the UI).
pub fn docs_jobs() -> (bool, bool, bool) {
    (CHECKING.load(Ordering::SeqCst), DISTILLING.load(Ordering::SeqCst), ASKING.load(Ordering::SeqCst))
}

/// Everything the Design doc tab shows.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GddView {
    pub exists: bool,
    pub doc: GddDoc,
    pub links: Vec<Link>,
    pub stale: BTreeMap<String, (i64, String)>,
    pub findings: Vec<Finding>,
    /// idea id → (title, status label)
    pub features: BTreeMap<String, (String, String)>,
    /// backlog id → (prompt, status)
    pub backlog: BTreeMap<String, (String, String)>,
}

/// Result of a consistency check.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsistencyReport {
    pub findings: usize,
    pub dropped: Vec<String>,
    pub summary: String,
}

impl Studio {
    pub fn knowledge_settings(&self) -> KnowledgeSettings {
        KnowledgeSettings::load(&self.paths.root)
    }

    pub fn save_knowledge_settings(&self, s: &KnowledgeSettings) -> Result<()> {
        if s.inject_max_chars > 20_000 || s.inject_k > 20 {
            bail!("inject at most 20 items / 20000 characters");
        }
        s.save(&self.paths.root)
    }

    /// Commit studio-written docs (only `paths`), when enabled and inside a git repo.
    fn commit_docs(&self, paths: &[&str], message: &str) {
        if !self.knowledge_settings().commit_docs || !self.paths.root.join(".git").exists() {
            return;
        }
        match crate::gitops::commit_paths(&self.paths.root, paths, message) {
            Ok(Some(c)) => self.log(Level::Debug, "docs", format!("committed {} ({})", paths.join(", "), &c[..c.len().min(8)])),
            Ok(None) => {}
            Err(e) => self.log(Level::Warn, "docs", format!("could not commit {}: {e:#}", paths.join(", "))),
        }
    }

    // ------------------------------------------------------------- design doc

    pub fn gdd_doc(&self) -> GddDoc {
        gdd::load(&self.paths.root)
    }

    fn write_gdd(&self, text: &str, message: &str) -> Result<()> {
        let p = gdd::gdd_path(&self.paths.root);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, text)?;
        self.commit_docs(&[gdd::GDD_REL], message);
        kb::invalidate(&self.paths.root);
        Ok(())
    }

    /// Create Docs/GDD.md from the latest pitch (or a skeleton) when it is missing. `true` if created.
    pub fn gdd_ensure(&self) -> Result<bool> {
        if gdd::gdd_path(&self.paths.root).is_file() {
            return Ok(false);
        }
        let pitches = self.db.pitches().unwrap_or_default();
        let pick = pitches.iter().filter(|p| p.status == "promoted" || p.promoted_idea.is_some()).max_by_key(|p| p.created_ms).or_else(|| pitches.iter().max_by_key(|p| p.created_ms));
        let name = self.paths.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let text = match pick {
            Some(p) => gdd::seed(&p.title, Some(&p.body)),
            None => gdd::seed(&name, None),
        };
        self.write_gdd(&text, "docs(gdd): create the design doc")?;
        self.log(Level::Info, "gdd", format!("created {} {}", gdd::GDD_REL, pick.map(|p| format!("from the pitch \"{}\"", p.title)).unwrap_or_else(|| "(skeleton)".into())));
        Ok(true)
    }

    /// Write `{#id}` anchors into every heading that has none.
    pub fn gdd_pin_ids(&self) -> Result<usize> {
        let doc = self.gdd_doc();
        let (text, n) = gdd::pin_ids(&doc.text);
        if n > 0 {
            self.write_gdd(&text, "docs(gdd): pin section ids")?;
        }
        Ok(n)
    }

    /// Replace one section's own text (in-app editor). Clears its stale mark.
    pub fn gdd_save_section(&self, id: &str, body: &str) -> Result<()> {
        let doc = self.gdd_doc();
        let title = doc.section(id).map(|s| s.title.clone()).with_context(|| format!("no section `{id}`"))?;
        let text = gdd::replace_body(&doc.text, id, body)?;
        self.write_gdd(&text, &format!("docs(gdd): update \"{title}\""))?;
        gdd::clear_stale(&self.db, id)?;
        Ok(())
    }

    pub fn gdd_link(&self, section: &str, kind: LinkKind, target: &str) -> Result<()> {
        if self.gdd_doc().section(section).is_none() {
            bail!("no section `{section}` in {}", gdd::GDD_REL);
        }
        gdd::link(&self.db, section, kind, target)?;
        Ok(())
    }

    pub fn gdd_unlink(&self, section: &str, kind: LinkKind, target: &str) -> Result<()> {
        gdd::unlink(&self.db, section, kind, target)?;
        Ok(())
    }

    pub fn gdd_clear_stale(&self, section: &str) -> Result<()> {
        gdd::clear_stale(&self.db, section)?;
        Ok(())
    }

    fn feature_status(&self, idea: &crate::db::IdeaRow) -> String {
        if self.main_merge_commit(&idea.id).is_some() {
            return "merged".into();
        }
        if self.db.meta_get(&format!("merge-done:{}", idea.id)).ok().flatten().is_some() {
            return "ready to merge".into();
        }
        match idea.gate {
            crate::blueprint::GateState::Approved => "in progress".into(),
            crate::blueprint::GateState::Rejected => "rejected".into(),
            crate::blueprint::GateState::AwaitingApproval => "awaiting approval".into(),
            g => format!("{g:?}").to_lowercase(),
        }
    }

    pub fn gdd_view(&self) -> Result<GddView> {
        let exists = gdd::gdd_path(&self.paths.root).is_file();
        let links = gdd::links(&self.db)?;
        let ideas: BTreeSet<&str> = links.iter().filter(|l| l.kind == LinkKind::Feature).map(|l| l.target.as_str()).collect();
        let mut features = BTreeMap::new();
        for i in self.db.ideas()?.into_iter().filter(|i| ideas.contains(i.id.as_str())) {
            let status = self.feature_status(&i);
            features.insert(i.id.clone(), (i.blueprint.as_ref().map(|b| b.title.clone()).unwrap_or(i.title.clone()), status));
        }
        let backlog = self.db.backlog_items()?.into_iter().map(|b| (b.id.to_string(), (b.prompt.lines().next().unwrap_or_default().to_owned(), format!("{:?}", b.status).to_lowercase()))).collect();
        Ok(GddView { exists, doc: self.gdd_doc(), links, stale: gdd::stale(&self.db)?, findings: gdd::findings(&self.db, true)?, features, backlog })
    }

    fn tunables_excerpt(&self) -> String {
        let mut out = String::new();
        for dir in ["Design/balance", "Docs/Balance"] {
            let Ok(rd) = std::fs::read_dir(self.paths.root.join(dir)) else { continue };
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml" || x == "csv")).collect();
            files.sort();
            for p in files.into_iter().take(12) {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    let head: String = t.lines().take(40).collect::<Vec<_>>().join("\n");
                    out += &format!("--- {}/{}\n{head}\n", dir, p.file_name().unwrap_or_default().to_string_lossy());
                }
                if out.len() > 4000 {
                    return out;
                }
            }
        }
        out
    }

    /// Run the consistency check (one read-only Ideation turn); findings land in the review list.
    pub async fn gdd_check_consistency(self: Arc<Self>) -> Result<ConsistencyReport> {
        let _flag = Flag::take(&CHECKING, "a design doc check")?;
        let doc = self.gdd_doc();
        if doc.sections.is_empty() {
            bail!("{} is missing or has no sections — create it first", gdd::GDD_REL);
        }
        let mut features = vec![];
        for i in self.db.ideas()? {
            let Some(bp) = i.blueprint.as_ref() else { continue };
            if self.is_quick_edit(&i.id) || matches!(i.gate, crate::blueprint::GateState::Rejected) {
                continue;
            }
            features.push(gdd::FeatureNote {
                idea: i.id.clone(),
                title: bp.title.clone(),
                summary: bp.summary.clone(),
                sections: gdd::sections_for(&self.db, LinkKind::Feature, &i.id)?,
                merged: self.main_merge_commit(&i.id).is_some(),
            });
        }
        let stale: BTreeSet<String> = gdd::stale(&self.db)?.into_keys().collect();
        let prompt = gdd::consistency_prompt(&doc, &features, &self.tunables_excerpt(), &stale, 60_000);
        self.log(Level::Info, "gdd", format!("checking {} section(s) of {} against the project…", doc.sections.len(), gdd::GDD_REL));
        let mut out = self.structured_turns(Role::IdeationGeneralist, "gdd-consistency", &[prompt], gdd::consistency_schema()).await?;
        let v = out.pop().context("no reply")?;
        // the doc may have changed while the agent worked: validate against the current text
        let now = self.gdd_doc();
        let (found, dropped) = gdd::parse_findings(&v, &now)?;
        gdd::store_findings(&self.db, crate::db::now_ms(), &found)?;
        for d in &dropped {
            self.log(Level::Debug, "gdd", format!("dropped a finding: {d}"));
        }
        let summary = v.get("summary").and_then(Value::as_str).unwrap_or_default().to_owned();
        self.log(Level::Info, "gdd", format!("design doc check: {} mismatch(es){}", found.len(), if dropped.is_empty() { String::new() } else { format!(", {} unusable entr(ies) dropped", dropped.len()) }));
        if !found.is_empty() {
            self.toast("Design doc check", &format!("{} mismatch(es) to review in the Design doc tab", found.len()));
        }
        Ok(ConsistencyReport { findings: found.len(), dropped, summary })
    }

    fn open_finding(&self, id: i64) -> Result<Finding> {
        let f = gdd::finding(&self.db, id)?.with_context(|| format!("no finding #{id}"))?;
        if f.status != FindingStatus::Open {
            bail!("finding #{id} is already {:?}", f.status);
        }
        Ok(f)
    }

    /// "Update doc": apply the finding's patch to Docs/GDD.md (committed) and clear the stale mark.
    pub fn gdd_apply_finding(&self, id: i64) -> Result<()> {
        let f = self.open_finding(id)?;
        if f.suggestion != Suggestion::UpdateDoc {
            bail!("finding #{id} suggests a code change — use Create backlog task");
        }
        let doc = self.gdd_doc();
        let text = gdd::apply_patch(&doc.text, &f.section_id, &f.patch_find, &f.patch_replace)?;
        let title = doc.section(&f.section_id).map(|s| s.title.clone()).unwrap_or_else(|| f.section_id.clone());
        self.write_gdd(&text, &format!("docs(gdd): \"{title}\" — {}", truncate_line(&f.claim, 60)))?;
        gdd::set_finding_status(&self.db, id, FindingStatus::Applied, None)?;
        gdd::clear_stale(&self.db, &f.section_id)?;
        self.log(Level::Info, "gdd", format!("updated section `{}` (finding #{id})", f.section_id));
        Ok(())
    }

    /// "Create backlog task": queue the fix (linked to the section). Returns the backlog id.
    pub fn gdd_finding_to_task(&self, id: i64) -> Result<i64> {
        let f = self.open_finding(id)?;
        let title = if f.task_title.is_empty() { format!("Match the design doc: {}", truncate_line(&f.claim, 70)) } else { f.task_title.clone() };
        let prompt = format!(
            "{title}\n\n{}\n\nDesign doc: {}#{} says: \"{}\"\nCurrent implementation: {}",
            if f.task_detail.is_empty() { "Change the implementation so it matches the design doc." } else { &f.task_detail },
            gdd::GDD_REL,
            f.section_id,
            f.claim,
            if f.evidence.is_empty() { "(see the section)" } else { &f.evidence }
        );
        let bid = self.enqueue(&prompt, &["gdd".to_owned()], &[], 3)?;
        gdd::link(&self.db, &f.section_id, LinkKind::Backlog, &bid.to_string())?;
        gdd::set_finding_status(&self.db, id, FindingStatus::Tasked, Some(&format!("backlog #{bid}")))?;
        Ok(bid)
    }

    pub fn gdd_dismiss_finding(&self, id: i64) -> Result<()> {
        self.open_finding(id)?;
        gdd::set_finding_status(&self.db, id, FindingStatus::Dismissed, Some("dismissed by the developer"))
    }

    // ------------------------------------------------------------------ hooks

    /// Blueprint ready: link the sections it names in `gddSections`.
    pub(crate) fn docs_blueprint_ready(&self, idea: &str, bp: &crate::blueprint::FeatureBlueprint) {
        if bp.gdd_sections.is_empty() {
            return;
        }
        match gdd::link_blueprint(&self.db, idea, bp, &self.gdd_doc()) {
            Ok(ids) if !ids.is_empty() => self.log(Level::Debug, "gdd", format!("{idea} → sections {}", ids.join(", "))),
            Ok(_) => {}
            Err(e) => self.log(Level::Warn, "gdd", format!("linking {idea}: {e:#}")),
        }
    }

    fn write_adr(&self, d: kb::Decision) -> Option<String> {
        match kb::write_decision(&self.paths.root, d) {
            Ok((path, d)) => {
                self.commit_docs(&[&path], &format!("docs(decisions): {} {}", d.id(), truncate_line(&d.title, 60)));
                kb::invalidate(&self.paths.root);
                self.log(Level::Info, "knowledge", format!("{} {} ({path})", d.id(), d.title));
                Some(d.id())
            }
            Err(e) => {
                self.log(Level::Warn, "knowledge", format!("could not write a decision record: {e:#}"));
                None
            }
        }
    }

    /// Tier-1 decision → ADR (approval: chosen approach + alternatives; rejection: the feedback).
    pub(crate) fn docs_on_gate_decision(&self, idea: &str, decision: &GateDecision) {
        if !self.knowledge_settings().capture_decisions || self.is_quick_edit(idea) {
            return;
        }
        let Ok(Some(row)) = self.db.idea(idea) else { return };
        match decision {
            GateDecision::Approve => {
                if let Some(bp) = row.blueprint.as_ref() {
                    self.write_adr(kb::adr_from_blueprint(idea, &row.prompt, bp));
                }
            }
            GateDecision::Reject { reason } => {
                let title = row.blueprint.as_ref().map(|b| b.title.clone()).unwrap_or(row.title.clone());
                self.write_adr(kb::adr_rejected(idea, &title, &row.prompt, reason));
            }
            GateDecision::EditConstraints { .. } => {} // captured with the approval (constraints are part of its context)
        }
    }

    /// Merged into the user's branch: stale marks, ADR → Implemented, conventions counter.
    pub(super) fn mark_merged_docs_stale(&self, idea:&str, title:&str) {
        kb::invalidate(&self.paths.root);
        match gdd::mark_stale_for_feature(&self.db, idea, &format!("{title} was merged")) {
            Ok(ids) if !ids.is_empty() => self.log(Level::Info, "gdd", format!("design doc section(s) {} may be stale after merging {title}", ids.join(", "))),
            Ok(_) => {}
            Err(e) => self.log(Level::Warn, "gdd", format!("{e:#}")),
        }
    }

    pub(crate) fn docs_on_merge(&self, idea: &str, title: &str, commit: &str) {
        self.mark_merged_docs_stale(idea,title);
        let opts = self.knowledge_settings();
        if opts.capture_decisions && !self.is_quick_edit(idea) {
            let existing = kb::find_by_source(&self.paths.root, &format!("blueprint:{idea}")).map(|(_, d)| d);
            let summary = self.db.idea(idea).ok().flatten().and_then(|r| r.blueprint.map(|b| b.summary)).unwrap_or_default();
            let files = crate::worktree::git(&self.paths.root, &["diff", "--shortstat", &format!("{commit}^1"), commit]).unwrap_or_default();
            // The approved tree must remain HEAD. Preserve the decision and
            // exact commit locally without a second, unverified project write.
            let record=kb::adr_implemented(existing, idea, title, &summary, commit, files.trim());
            if let Err(e)=serde_json::to_string(&record).map_err(anyhow::Error::from).and_then(|v|self.db.meta_set(&format!("merge-decision:{idea}"),&v)){
                self.log(Level::Warn,"knowledge",format!("Could not save the local merge decision: {e:#}"));
            }
        }
        let n: u32 = self.db.meta_get(DISTILL_COUNTER).ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(0) + 1;
        let _ = self.db.meta_set(DISTILL_COUNTER, &n.to_string());
        kb::invalidate(&self.paths.root);
    }

    /// `remember: <text>` / `/remember <text>` typed into the prompt box → a "Noted" ADR.
    pub(crate) fn docs_remember_prefix(&self, prompt: &str) -> Option<Result<String>> {
        let t = prompt.trim_start();
        let lower = t.to_ascii_lowercase();
        let rest = ["remember:", "/remember "].iter().find(|p| lower.starts_with(*p)).map(|p| t[p.len()..].trim())?;
        Some(self.kb_remember(rest, "prompt"))
    }

    pub(crate) fn docs_poller(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let s = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let every = s.knowledge_settings().distill_every_merges;
                let n: u32 = s.db.meta_get(DISTILL_COUNTER).ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(0);
                if every == 0 || n < every || DISTILLING.load(Ordering::SeqCst) || !s.kb_proposals().is_empty() {
                    continue;
                }
                if let Err(e) = s.clone().kb_distill_conventions().await {
                    s.log(Level::Warn, "knowledge", format!("conventions distillation: {e:#}"));
                    let _ = s.db.meta_set(DISTILL_COUNTER, "0"); // don't retry every minute
                }
            }
        })
    }

    // -------------------------------------------------------------- knowledge

    /// "Remember this": a Noted ADR (committed). Returns its id.
    pub fn kb_remember(&self, text: &str, origin: &str) -> Result<String> {
        if text.trim().len() < 3 {
            bail!("nothing to remember");
        }
        let d = kb::adr_remember(text, &format!("remember:{origin}:{}", crate::db::now_ms()));
        self.write_adr(d).context("could not write the decision record (see the log)")
    }

    /// Re-scan changed sources now ("Refresh index").
    pub fn kb_refresh(&self) -> Result<RefreshStats> {
        kb::refresh_now(&self.paths.root, Some(&self.db))
    }

    pub fn kb_search(&self, query: &str, k: usize, kinds: Option<&[Kind]>) -> Result<Vec<Hit>> {
        kb::search_cached(&self.paths.root, Some(&self.db), query, k, kinds)
    }

    pub fn kb_get(&self, key: &str) -> Option<KbDoc> {
        kb::with_kb(&self.paths.root, Some(&self.db), Duration::from_secs(30), |k| k.get(key)).ok().flatten()
    }

    pub fn kb_recent_decisions(&self, n: usize) -> Vec<KbDoc> {
        kb::with_kb(&self.paths.root, Some(&self.db), Duration::from_secs(30), |k| k.recent_decisions(n)).unwrap_or_default()
    }

    /// "Ask": a read-only turn answering from the retrieved items, with citations.
    pub async fn kb_ask(self: Arc<Self>, question: String) -> Result<Answer> {
        let _flag = Flag::take(&ASKING, "a knowledge question")?;
        let q = question.trim().to_owned();
        if q.is_empty() {
            bail!("ask a question, e.g. \"why does the grapple use a spring joint?\"");
        }
        let hits = self.kb_search(&q, 8, None)?;
        if hits.is_empty() {
            return Ok(Answer { question: q, answer: "Nothing in the knowledge base matches this yet (decisions, conventions, design doc, commits, gate feedback, code comments). Try other words, or record the answer with \"Remember this\".".into(), citations: vec![], unknown_citations: vec![] });
        }
        let docs: Vec<KbDoc> = hits.iter().map(|h| self.kb_get(&h.key).unwrap_or(KbDoc { key: h.key.clone(), kind: h.kind, title: h.title.clone(), path: h.path.clone(), line: h.line, body: h.snippet.clone() })).collect();
        let prompt = kb::ask_prompt(&q, &hits, &docs);
        let mut out = self.structured_turns(Role::IdeationGeneralist, "kb-ask", &[prompt], kb::ask_schema()).await?;
        kb::parse_answer(&q, &out.pop().context("no reply")?, &hits)
    }

    fn recent_merges(&self, n: usize) -> Vec<MergeNote> {
        let mut recs: Vec<(i64, MergeNote)> = self
            .db
            .meta_prefixed("main-merge:")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(k, v)| {
                let v: Value = serde_json::from_str(&v).ok()?;
                let commit = v["commit"].as_str()?.to_owned();
                let files = crate::worktree::git(&self.paths.root, &["diff", "--name-only", &format!("{commit}^1"), &commit]).unwrap_or_default().lines().map(str::to_owned).collect();
                Some((v["at"].as_i64().unwrap_or(0), MergeNote { idea: k.trim_start_matches("main-merge:").to_owned(), title: v["title"].as_str().unwrap_or_default().to_owned(), commit, files }))
            })
            .collect();
        recs.sort_by_key(|r| std::cmp::Reverse(r.0));
        recs.into_iter().take(n).map(|(_, m)| m).collect()
    }

    /// Ask an agent for an updated Docs/CONVENTIONS.md → a pending proposal (diff) or `None` when unchanged.
    pub async fn kb_distill_conventions(self: Arc<Self>) -> Result<Option<i64>> {
        let _flag = Flag::take(&DISTILLING, "conventions distillation")?;
        let path = self.paths.root.join(kb::CONVENTIONS_REL);
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        let merges = self.recent_merges(10);
        let memories: String = crate::roles::ALL_ROLES
            .iter()
            .filter_map(|r| std::fs::read_to_string(self.paths.root.join(".gamedev-agent").join(r.dir()).join("MEMORY.md")).ok().map(|m| format!("[{}]\n{}\n", r.dir(), m.trim())))
            .collect();
        let prompt = kb::conventions_prompt(&current, &merges, &memories);
        self.log(Level::Info, "knowledge", format!("distilling conventions from {} merge(s)…", merges.len()));
        let mut out = self.structured_turns(Role::UnitySystems, "kb-conventions", &[prompt], kb::conventions_schema()).await?;
        let v = out.pop().context("no reply")?;
        let content = kb::validate_conventions(v.get("content").and_then(Value::as_str).unwrap_or_default())?;
        let _ = self.db.meta_set(DISTILL_COUNTER, "0");
        if content.trim() == current.trim() {
            self.log(Level::Info, "knowledge", "conventions unchanged");
            return Ok(None);
        }
        let id = kb::add_proposal(&self.db, kb::CONVENTIONS_REL, &current, &content, v.get("summary").and_then(Value::as_str).unwrap_or_default())?;
        self.toast("Conventions update proposed", "Review the diff in the Knowledge tab");
        Ok(Some(id))
    }

    pub fn kb_proposals(&self) -> Vec<Proposal> {
        kb::proposals(&self.db, true).unwrap_or_default()
    }

    /// Accept (write + commit) or reject a pending proposal. Refuses when the file changed since.
    pub fn kb_decide_proposal(&self, id: i64, accept: bool) -> Result<()> {
        let p = kb::proposal(&self.db, id)?.with_context(|| format!("no proposal #{id}"))?;
        if !accept {
            return kb::set_proposal_status(&self.db, id, "rejected");
        }
        let path = self.paths.root.join(&p.path);
        let now = std::fs::read_to_string(&path).unwrap_or_default();
        if now.trim() != p.old.trim() {
            bail!("{} changed since this proposal was made — distill again", p.path);
        }
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, &p.new)?;
        kb::set_proposal_status(&self.db, id, "accepted")?;
        self.commit_docs(&[&p.path], "docs: update conventions");
        kb::invalidate(&self.paths.root);
        Ok(())
    }
}

fn truncate_line(s: &str, max: usize) -> String {
    let first = s.lines().next().unwrap_or_default();
    if first.chars().count() <= max {
        first.to_owned()
    } else {
        format!("{}…", first.chars().take(max).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StudioConfig;

    async fn studio() -> (tempfile::TempDir, Arc<Studio>) {
        let repo = crate::worktree::tests::init_repo();
        std::fs::write(repo.path().join(".git/info/exclude"), "/.gamedev-studio/\n").unwrap();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(repo.path(), StudioConfig::default(), tx).await.unwrap();
        (repo, s)
    }

    fn clean(root: &std::path::Path) -> bool {
        crate::gitops::tracked_changes(root).unwrap().is_empty() && crate::worktree::git(root, &["status", "--porcelain"]).unwrap().trim().is_empty()
    }

    #[tokio::test]
    async fn gdd_lifecycle_links_stale_and_findings() {
        let (repo, s) = studio().await;
        let root = repo.path();
        assert!(s.gdd_ensure().unwrap());
        assert!(!s.gdd_ensure().unwrap(), "only when missing");
        assert!(clean(root), "the new GDD is committed on its own");
        assert!(s.gdd_doc().section("core-loop").is_some());

        // a blueprint names sections → links; a merge marks them stale
        let idea = s.db.create_idea("Dash", "air dash", "feature", None).unwrap();
        let mut bp = crate::blueprint::tests::sample();
        bp.gdd_sections = vec!["mechanics".into(), "nope".into()];
        s.docs_blueprint_ready(&idea, &bp);
        assert_eq!(gdd::sections_for(&s.db, LinkKind::Feature, &idea).unwrap(), ["mechanics"]);
        s.docs_on_merge(&idea, "Dash", "HEAD");
        let v = s.gdd_view().unwrap();
        assert!(v.exists && v.stale.contains_key("mechanics") && v.features.contains_key(&idea));
        assert_eq!(s.db.meta_get(DISTILL_COUNTER).unwrap().as_deref(), Some("1"));

        // editing the section clears the mark and commits
        s.gdd_save_section("mechanics", "Dash: 20 stamina, 1.5 s cooldown.").unwrap();
        assert!(!s.gdd_view().unwrap().stale.contains_key("mechanics"));
        assert!(clean(root));

        // findings: apply / task / dismiss
        let f = gdd::NewFinding {
            section_id: "mechanics".into(),
            claim: "Dash costs 20 stamina".into(),
            evidence: "Dash.cs:3 cost=25".into(),
            suggestion: Suggestion::UpdateDoc,
            patch_find: "20 stamina".into(),
            patch_replace: "25 stamina".into(),
            task_title: String::new(),
            task_detail: String::new(),
        };
        let task = gdd::NewFinding { suggestion: Suggestion::CreateTask, section_id: "controls".into(), task_title: "Add gamepad dash".into(), ..f.clone() };
        let ids = gdd::store_findings(&s.db, 1, &[f.clone(), task]).unwrap();
        assert!(s.gdd_finding_to_task(ids[0]).is_ok(), "any open finding can become a task");
        let ids = gdd::store_findings(&s.db, 2, std::slice::from_ref(&f)).unwrap();
        s.gdd_apply_finding(ids[0]).unwrap();
        assert!(s.gdd_doc().section("mechanics").unwrap().body.contains("25 stamina"));
        assert!(s.gdd_apply_finding(ids[0]).is_err(), "already applied");
        assert!(clean(root));
        let open = gdd::findings(&s.db, true).unwrap();
        let t = open.iter().find(|f| f.section_id == "controls").unwrap();
        let bid = s.gdd_finding_to_task(t.id).unwrap();
        assert!(s.db.backlog_item(bid).unwrap().unwrap().prompt.starts_with("Add gamepad dash"));
        assert!(gdd::sections_for(&s.db, LinkKind::Backlog, &bid.to_string()).unwrap().contains(&"controls".to_string()));
        assert!(s.gdd_view().unwrap().findings.is_empty());

        // pinning ids on a hand-written doc
        std::fs::write(gdd::gdd_path(root), "# G\n\n## Combat\n\ntext\n").unwrap();
        assert_eq!(s.gdd_pin_ids().unwrap(), 2);
        assert!(s.gdd_doc().sections.iter().all(|x| x.anchored));
        s.shutdown().await;
    }

    #[tokio::test]
    async fn decisions_are_captured_and_searchable() {
        let (repo, s) = studio().await;
        let root = repo.path();
        let idea = s.db.create_idea("Grapple", "add a grapple hook", "feature", None).unwrap();
        let mut bp = crate::blueprint::tests::sample();
        bp.alternatives = vec!["Raycast pull — no swing feel".into()];
        s.db.set_blueprint(&idea, &bp).unwrap();
        s.docs_on_gate_decision(&idea, &GateDecision::Approve);
        let (_, d) = kb::find_by_source(root, &format!("blueprint:{idea}")).unwrap();
        assert_eq!((d.number, d.status.as_str()), (1, "Accepted"));
        assert!(clean(root), "ADR committed");

        // The searchable record is updated, while the reviewed tree stays fixed.
        let head = crate::worktree::git(root, &["rev-parse", "HEAD"]).unwrap();
        s.docs_on_merge(&idea, "Grapple Hook", head.trim());
        let (_, d) = kb::find_by_source(root, &format!("blueprint:{idea}")).unwrap();
        assert_eq!((d.number,d.status.as_str()),(1,"Accepted"));
        assert_eq!(crate::worktree::git(root,&["rev-parse","HEAD"]).unwrap(),head);
        assert!(s.kb_get("ADR-0001").unwrap().title.contains("Implemented"));
        assert_eq!(kb::decisions(root).len(), 1);

        // rejection + remember
        let other = s.db.create_idea("Crafting", "crafting system", "feature", None).unwrap();
        s.docs_on_gate_decision(&other, &GateDecision::Reject { reason: "out of scope for M1".into() });
        let id = s.docs_remember_prefix("remember: Always use UniTask for async code").unwrap().unwrap();
        assert_eq!(id, "ADR-0003");
        assert!(s.docs_remember_prefix("make the jump higher").is_none());
        assert!(s.kb_remember(" ", "x").is_err());
        assert!(clean(root));

        let hits = s.kb_search("grapple swing raycast", 5, None).unwrap();
        assert_eq!(hits[0].key, "ADR-0001", "{hits:?}");
        assert_eq!(s.kb_search("unitask async", 3, Some(&[Kind::Decision])).unwrap()[0].key, "ADR-0003");
        assert!(s.kb_get("ADR-0002").unwrap().title.contains("Rejected: Crafting"));
        assert_eq!(s.kb_recent_decisions(2).iter().map(|d| d.key.as_str()).collect::<Vec<_>>(), ["ADR-0003", "ADR-0002"]);

        // quick edits and disabled capture write nothing
        let q = s.db.create_idea("tweak", "quick", "quick-edit", None).unwrap();
        s.db.meta_set(&format!("quick-edit:{q}"), "1").unwrap();
        s.docs_on_gate_decision(&q, &GateDecision::Reject { reason: "x".into() });
        s.save_knowledge_settings(&KnowledgeSettings { capture_decisions: false, ..Default::default() }).unwrap();
        s.docs_on_gate_decision(&other, &GateDecision::Approve);
        assert_eq!(kb::decisions(root).len(), 3);

        // injected into a task agent's instructions
        let spec = s.spec(Role::UnitySystems, Some(&idea), None, root, crate::codex::protocol::SandboxMode::ReadOnly, None);
        assert!(spec.developer_instructions.contains("[ADR-0001]"), "knowledge injected");
        s.shutdown().await;
    }

    #[tokio::test]
    async fn conventions_proposal_accept_reject() {
        let (repo, s) = studio().await;
        let root = repo.path();
        let a = kb::add_proposal(&s.db, kb::CONVENTIONS_REL, "", "# Conventions\n\n- SM_<Name>.fbx\n", "first").unwrap();
        assert_eq!(s.kb_proposals().len(), 1);
        s.kb_decide_proposal(a, true).unwrap();
        assert!(std::fs::read_to_string(root.join(kb::CONVENTIONS_REL)).unwrap().contains("SM_<Name>"));
        assert!(clean(root) && s.kb_proposals().is_empty());
        // stale proposal (file changed since) is refused
        let b = kb::add_proposal(&s.db, kb::CONVENTIONS_REL, "# old\n", "# new\n\n- x\n", "").unwrap();
        assert!(format!("{:#}", s.kb_decide_proposal(b, true).unwrap_err()).contains("changed since"));
        s.kb_decide_proposal(b, false).unwrap();
        assert!(s.kb_proposals().is_empty());
        s.shutdown().await;
    }
}
