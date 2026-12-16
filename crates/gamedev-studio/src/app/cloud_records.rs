//! Read the shared Studio reports after a paired project sync. Local-only ideas stay in Studio's own database.
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Clone, Deserialize)]
pub(super) struct Record {
    pub title: String,
    pub summary: String,
    pub tasks: Vec<Task>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Task {
    pub id: String,
    pub title: String,
    pub role: String,
    pub detail: String,
    pub deps: Vec<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct TaskState {
    pub id: String,
    pub state: String,
    pub attempts: Option<u32>,
    pub summary: Option<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Change {
    pub path: String,
    pub before: Option<String>,
    #[serde(rename="partnerBefore")]
    pub partner_before: Option<String>,
    pub after: Option<String>,
}
#[derive(Clone, Deserialize)]
pub(super) struct ReviewFile {
    pub path: String,
    pub hash: String,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewItem {
    pub id: u64,
    pub asset_id: String,
    pub revision: u64,
    pub notes: String,
    pub asset: ReviewFile,
    pub previews: Vec<ReviewFile>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Proposal {
    pub role: String,
    pub kind: String,
    pub text: String,
    pub heading: Option<String>,
    pub priority: Option<u32>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Resolution {
    pub preserved: Vec<String>,
    pub published: usize,
}
#[derive(Clone, Default, Deserialize)]
pub(super) struct Execution {
    pub tasks: Vec<TaskState>,
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub reviews: Vec<ReviewItem>,
    #[serde(default)]
    pub proposals: Vec<Proposal>,
    pub resolution: Option<Resolution>,
    pub closure: Option<Closure>,
}
#[derive(Clone, Deserialize)]
pub(super) struct Closure {
    pub followup: Option<String>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CloudFlow {
    pub gate: String,
    pub blueprint_digest: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub sequence: u64,
    pub blueprint: Record,
    #[serde(default)]
    pub execution: Option<Execution>,
    pub standalone_asset: Option<serde_json::Value>,
    #[serde(skip)]
    pub digest: String,
    #[serde(skip)]
    pub review: Option<MergeReview>,
}

pub(super) fn valid_job(s: &str) -> bool {
    let Some(id) = s.strip_prefix("cloud-") else {
        return false;
    };
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

pub(super) fn read(root: &Path) -> Result<Vec<CloudFlow>> {
    let dir = root.join("Docs").join("Blueprints");
    if !dir.exists() {
        return Ok(vec![]);
    }
    ensure!(
        dir.canonicalize()? == root.canonicalize()?.join("Docs/Blueprints"),
        "Unsafe workflow folder"
    );
    let mut flows = BTreeMap::<String, CloudFlow>::new();
    let mut sequences = std::collections::BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(job) = name
            .to_str()
            .and_then(|n| n.strip_suffix(".json"))
            .filter(|n| valid_job(n))
        else {
            continue;
        };
        ensure!(
            entry.file_type()?.is_file() && entry.metadata()?.len() <= 4 * 1024 * 1024,
            "Invalid shared workflow file"
        );
        let bytes = fs::read(entry.path())?;
        let mut flow: CloudFlow = serde_json::from_slice(&bytes)?;
        if flow.source.is_empty() {
            flow.source = job.to_owned();
        }
        ensure!(
            valid_job(&flow.source)
                && flow.blueprint_digest.len() == 64
                && flow.blueprint_digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid workflow identity"
        );
        if !sequences.insert((flow.source.clone(), flow.sequence)) {
            bail!("Conflicting workflow records");
        }
        flow.digest = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if flows
            .get(&flow.source)
            .is_none_or(|prior| prior.sequence < flow.sequence)
        {
            flows.insert(flow.source.clone(), flow);
        }
    }
    let mut rows: Vec<_> = flows.into_values().filter(|f|!removed(root,f)).collect();
    for row in &mut rows {
        if row.gate=="ready-for-review" {
            row.review=if let Some(exec)=&row.execution {MergeReview::load(root,&exec.changes).ok()} else {Some(MergeReview::default())};
            if row.standalone_asset.is_some() && row.review.as_ref().is_some_and(|review|!review.conflicts.is_empty()){row.review=None;}
        }
    }
    rows.sort_by(|a, b| {
        a.blueprint
            .title
            .cmp(&b.blueprint.title)
            .then(a.source.cmp(&b.source))
    });
    Ok(rows)
}


// Resolve a cloud selection from the same validated records as the desktop
// board. A phone request supplies only an identity, never a path or a script.
pub(crate) fn film_evidence(root:&Path, id:&str) -> Result<Option<serde_json::Value>> {
    use crate::backend::film::excerpt;
    use serde_json::json;
    if !valid_job(id){return Ok(None)}
    let Some(flow)=read(root)?.into_iter().find(|r| r.source==id) else{return Ok(None)};
    let tasks=flow.blueprint.tasks.iter().map(|t|{
        let state=flow.execution.as_ref().and_then(|e|e.tasks.iter().find(|a|a.id==t.id));
        json!({"id":t.id,"depends":t.deps,"detail":excerpt(&t.detail,260),"title":excerpt(&t.title,108),"status":state.map(|a|a.state.as_str()).unwrap_or("planned"),
               "attempts":state.and_then(|a|a.attempts).unwrap_or(0),
               "summary":excerpt(state.and_then(|a|a.summary.as_deref()).unwrap_or_default(),460)})
    }).collect::<Vec<_>>();
    Ok(Some(json!({"title":excerpt(&flow.blueprint.title,130),"goal":excerpt(&flow.blueprint.summary,200),
                   "gate":flow.gate,"tasks":tasks,"source":"cloud"})))
}

pub(super) fn reviewed_file(root: &Path, source: &str, relative: &str, expected: &str) -> Result<std::path::PathBuf> {
    use std::io::Read;
    ensure!(valid_job(source) && relative.starts_with(&format!("_Staging/Workflows/{source}/")), "Invalid workflow preview");
    ensure!(relative.split('/').all(|part|!part.is_empty() && part != "." && part != ".." && !part.contains('\\')), "Invalid preview path");
    let path=root.canonicalize()?.join(relative);
    ensure!(path.canonicalize()?==path && path.is_file(), "Invalid preview file");
    let mut file=fs::File::open(&path)?;
    ensure!(file.metadata()?.len()<=268435456, "Preview file exceeds workspace limit");
    let mut hash=Sha256::new();
    let mut buffer=[0_u8;65536];
    loop {
        let n=file.read(&mut buffer)?;
        if n==0 {break}
        hash.update(&buffer[..n]);
    }
    let actual:String=hash.finalize().iter().map(|b|format!("{b:02x}")).collect();
    ensure!(actual==expected, "Preview differs from reviewed revision");
    Ok(path)
}

// Recalculate from the synced checkout on each new workspace revision. Nothing
// read here can change the approved result. The worker recomputes the same
// fingerprint from its own immutable checkout before accepting any decision.
#[derive(Clone, Default)]
pub(super) struct MergeReview {
    pub fingerprint: String,
    pub current: Vec<Option<String>>,
    // A true value means the other half of a Unity pair was edited separately.
    pub conflicts: BTreeMap<String,bool>,
}

pub(super) fn group_key(path:&str)->&str {
    if path.starts_with("Assets/") { path.strip_suffix(".meta").unwrap_or(path) } else { path }
}

fn project_path(root:&Path,relative:&str)->Result<std::path::PathBuf> {
    ensure!(matches!(relative.split('/').next(),Some("Assets"|"Art"|"Docs"|"Design"|"Packages"|"ProjectSettings"|"Tests"|"_Staging")) &&
        !relative.starts_with("Docs/Studio/") && !relative.starts_with("Docs/Blueprints/") &&
        !relative.starts_with("_Staging/Workflows/") && relative.contains('/') && relative.len()<=2000, "Unexpected change");
    let mut dir=root.canonicalize()?;
    for part in relative.split('/') {
        ensure!(!part.starts_with('.') && !part.is_empty() && !part.contains(['\\',':']) &&
            !part.chars().any(char::is_control), "Invalid path");
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(meta)=>ensure!(!meta.file_type().is_symlink()&&dir.canonicalize()?==dir,"Unexpected file link"),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
    }
    Ok(dir)
}

fn current_digest(root:&Path,relative:&str,allow_directory:bool)->Result<Option<String>>{
    let path=project_path(root,relative)?;
    if !path.try_exists()? || (allow_directory && path.is_dir()) {return Ok(None)}
    ensure!(path.is_file() && path.metadata()?.len()<=268435456,"Unsupported project file");
    let mut file=fs::File::open(&path)?;
    let mut hasher=Sha256::new();
    use std::io::Read;
    let mut buffer=[0_u8;65536];
    loop {
        let n=file.read(&mut buffer)?;
        if n==0 {break}
        hasher.update(&buffer[..n]);
    }
    Ok(Some(hasher.finalize().iter().map(|b|format!("{b:02x}")).collect()))
}

pub(super) fn current_file(root:&Path,relative:&str,expected:&str)->Result<std::path::PathBuf>{
    ensure!(current_digest(root,relative,false)?.as_deref()==Some(expected),"File changed");
    project_path(root,relative)
}

impl MergeReview {
    fn load(root:&Path,changes:&[Change])->Result<Self>{
        let mut out=Self::default();
        let mut groups:BTreeMap<String,usize>=BTreeMap::new();
        let mut seen=std::collections::BTreeSet::new();
        for c in changes {
            ensure!(seen.insert(c.path.to_lowercase()),"Duplicate project change");
            *groups.entry(group_key(&c.path).to_owned()).or_default()+=1;
        }
        let mut lines=Vec::new();
        for c in changes {
            let key=group_key(&c.path);
            let current=current_digest(root,&c.path,false)?;
            let partner=if c.partner_before.is_some(){
                ensure!(c.path.starts_with("Assets/"),"Unexpected related file");
                let other=if key==c.path {format!("{key}.meta")}else{key.to_owned()};
                current_digest(root,&other,true)?
            } else { None };
            let related=partner.as_deref().unwrap_or("-");
            lines.push(format!("{}/{related}",current.as_deref().unwrap_or("-")));
            if current!=c.after {
                let locked=groups[key]==1 && c.partner_before.as_deref().is_some_and(|h|h!=related);
                if locked || current!=c.before {
                    out.conflicts.insert(key.to_owned(),locked);
                }
            }
            out.current.push(current);
        }
        ensure!(out.conflicts.is_empty() || changes.len()<=7000,"Too many conflicts to review together");
        out.fingerprint=Sha256::digest(lines.join("\n").as_bytes()).iter().map(|b|format!("{b:02x}")).collect();
        Ok(out)
    }

    pub(super) fn choice_key(&self,source:&str,group:&str)->String{
        format!("{source}/{}/{group}",self.fingerprint)
    }
    pub(super) fn suffix(&self,source:&str,changes:&[Change],chosen:&std::collections::HashMap<String,bool>)->Option<String>{
        if self.conflicts.is_empty(){return Some(String::new())}
        let mut bits=String::new();
        for c in changes {
            let group=group_key(&c.path);
            let use_worker=if let Some(locked)=self.conflicts.get(group){
                let take=*chosen.get(&self.choice_key(source,group))?;
                if *locked&&take{return None}
                take
            } else {true};
            bits.push(if use_worker{'1'}else{'0'});
        }
        Some(format!(" choices-v1 {} {bits}",self.fingerprint))
    }
}

#[cfg(test)]
mod workflow_resolution_tests {
    use super::*;
    fn digest(raw:&str)->String{
        Sha256::digest(raw.as_bytes()).iter().map(|b|format!("{b:02x}")).collect()
    }
    #[test]
    fn exact_conflict_group_hash_matches_worker_and_iphone()->Result<()>{
        let root=tempfile::tempdir()?;
        fs::create_dir(root.path().join("Assets"))?;
        fs::create_dir(root.path().join("Docs"))?;
        let changes:Vec<_>=["Assets/Sprite.png","Assets/Sprite.png.meta","Docs/report.md"].iter().enumerate().map(|(n,path)|{
            fs::write(root.path().join(path),if n==1{"Mac"}else{"old"}).unwrap();
            Change{path:path.to_string(),before:Some(digest("old")),after:Some(digest("new")),partner_before:(n<2).then(||digest("old"))}
        }).collect();
        let review=MergeReview::load(root.path(),&changes)?;
        assert_eq!(review.fingerprint,"0f509abb6b6785748bd817373a5381425e00958110e049c297457b6e4fce34f5");
        let mut choices=std::collections::HashMap::new();
        assert!(review.suffix("card",&changes,&choices).is_none());
        choices.insert(review.choice_key("card","Assets/Sprite.png"),false);
        assert_eq!(review.suffix("card",&changes,&choices),Some(format!(" choices-v1 {} 001",review.fingerprint)));
        assert!(review.suffix("edited",&changes,&choices).is_none());
        fs::write(root.path().join("Docs/report.md"),"changed")?;
        assert!(MergeReview::load(root.path(),&changes)?.suffix("card",&changes,&choices).is_none());
        assert!(current_file(root.path(),"Docs/report.md",&digest("old")).is_err());
        assert!(current_file(root.path(),"Docs/../.git/config",&digest("old")).is_err());
        Ok(())
    }

    #[test]
    fn unrelated_metadata_must_not_get_combined_with_proposed_files()->Result<()>{
        let root=tempfile::tempdir()?;
        fs::create_dir(root.path().join("Assets"))?;
        fs::write(root.path().join("Assets/Card.asset.meta"),"newer")?;
        let changes=[Change{path:"Assets/Card.asset".into(),before:None,after:Some(digest("worker")),partner_before:Some("-".into())}];
        let review=MergeReview::load(root.path(),&changes)?;
        assert!(review.conflicts["Assets/Card.asset"]);
        let mut chosen=std::collections::HashMap::new();
        chosen.insert(review.choice_key("card","Assets/Card.asset"),true);
        assert!(review.suffix("card",&changes,&chosen).is_none());
        chosen.insert(review.choice_key("card","Assets/Card.asset"),false);
        assert!(review.suffix("card",&changes,&chosen).is_some());
        Ok(())
    }
}

pub(super) fn removable(flow:&CloudFlow)->bool {
    matches!(flow.gate.as_str(),"failed"|"rejected"|"discarded"|"applied"|"cancelled"|"completed"|"done"|"closed")
        && !flow.execution.as_ref().is_some_and(|e|e.tasks.iter().any(|t|t.state=="running"))
}

fn history_path(root:&Path,digest:&str,create:bool)->Result<std::path::PathBuf>{
    ensure!(digest.len()==64 && digest.bytes().all(|c|c.is_ascii_hexdigit()),"Invalid report digest");
    let mut dir=root.canonicalize()?;
    for folder in ["Docs","Studio","Removed"] {
        dir.push(folder);
        if create && !dir.try_exists()? {fs::create_dir(&dir)?;}
        if dir.try_exists()? {
            ensure!(dir.symlink_metadata()?.is_dir() && dir.canonicalize()?==dir,"Unexpected folder link");
        }
    }
    Ok(dir.join(format!("{digest}.txt")))
}

fn removed(root:&Path,flow:&CloudFlow)->bool{
    if !removable(flow) {return false;}
    history_path(root,&flow.digest,false).is_ok_and(|p| {
        p.symlink_metadata().is_ok_and(|m|m.is_file() && m.len()==8) && fs::read(p).is_ok_and(|b|b==b"removed\n")
    })
}

pub(super) fn remove_history(root:&Path,digest:&str)->Result<()> {
    use std::io::Write;
    ensure!(read(root)?.iter().any(|f|f.digest==digest && removable(f)),"The workflow changed. Sync and retry.");
    let path=history_path(root,digest,true)?;
    let mut f=fs::OpenOptions::new().create_new(true).write(true).open(path)?;
    f.write_all(b"removed\n")?;
    f.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod film_record_tests {
    use super::*;
    #[test]
    fn cloud_film_uses_pinned_report_and_no_local_task() -> Result<()> {
        let root=tempfile::tempdir()?;
        let id="cloud-00000000-1111-2222-3333-444444444444";
        let folder=root.path().join("Docs/Blueprints");
        fs::create_dir_all(&folder)?;
        let card=serde_json::json!({"gate":"completed","blueprintDigest":"a".repeat(64),
            "blueprint":{"title":"Menu audio","summary":"Listen on the title screen.",
                "tasks":[{"id":"sound","title":"Balance the chime","role":"audio","detail":"","deps":[]}]},
            "execution":{"tasks":[{"id":"sound","state":"done","summary":"Reduced clipping."}]}});
        fs::write(folder.join(format!("{id}.json")),serde_json::to_vec(&card)?)?;
        let evidence=film_evidence(root.path(),id)?.unwrap();
        assert_eq!(evidence["tasks"][0]["summary"],"Reduced clipping.");
        assert!(film_evidence(root.path(),"../cloud-invalid")?.is_none());
        assert!(film_evidence(root.path(),"cloud-11111111-1111-2222-3333-444444444444")?.is_none());
        Ok(())
    }
}
