//! Read-only diagnostics are scoped to this project, attached Editor and
//! selected platform. A successful check never authorizes build or publish.
use super::*;
use std::path::Path;

#[derive(Debug, PartialEq, Eq, Default, Clone, Copy)]
pub(super) enum Detail {
    #[default]
    Summary,
    Scenes,
    Support,
    Signing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scope {
    pub root: PathBuf,
    pub target: BuildTarget,
    pub epoch: String,
    pub head: Option<String>,
    tree: Option<u64>,
    assets: Option<u64>,
    active: String,
    dirty: bool,
}

#[derive(Debug)]
pub(super) struct Scene {
    pub path: String,
    pub found: bool,
    pub dirty: bool,
}

#[derive(Debug)]
pub(super) struct Report {
    pub inventory: Option<order::inventory::Inventory>,
    pub stamp: Option<String>,
    pub module: bool,
    pub host: bool,
    pub disabled: usize,
    pub scenes: Vec<Scene>,
}

pub(super) fn project_scene(path: &str) -> bool {
    (path.starts_with("Assets/") || path.starts_with("Packages/"))
        && path.ends_with(".unity")
        && path.len() <= 4096
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

pub(super) fn parse(value: &Value, scope: &Scope) -> Option<Report> {
    if value["schema"] != 1 || value["epoch"] != scope.epoch || value["target"] != scope.target.id()
    {
        return None;
    }
    let entries = value["scenes"].as_array()?;
    if entries.len() > 256 {
        return None;
    }
    let scenes = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let path = entry["path"].as_str()?;
            let found = entry["found"].as_bool()?;
            let dirty = entry["dirty"].as_bool()?;
            if entry["index"].as_u64() != Some(index as u64)
                || (!project_scene(path) && !(path.is_empty() && !found))
                || (dirty && !found)
            {
                return None;
            }
            Some(Scene {
                path: path.to_owned(),
                found,
                dirty,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let disabled = usize::try_from(value["disabled"].as_u64()?).ok()?;
    let inventory = match &value["sceneInventory"] {
        Value::Null => None,
        value => Some(order::inventory::Inventory::read(value, &scenes, disabled)?),
    };
    Some(Report {
        inventory,
        stamp: value["orderStamp"].as_str().filter(|s|s.len()==64 && s.bytes().all(|b|b.is_ascii_hexdigit())).map(str::to_owned),
        module: value["module"].as_bool()?,
        host: value["host"].as_bool()?,
        disabled,
        scenes,
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Issue {
    Unsupported,
    Busy,
    Changed,
    Unconfirmed,
    Invalid,
}
impl Issue {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unsupported => {
                "This bridge cannot inspect profiles. Check the scene list and modules in Unity."
            }
            Self::Busy => "Unity did not finish the check. Check Editor status, then retry.",
            Self::Changed => "Editor or project changed. Run a new check.",
            Self::Unconfirmed => "Scene list change unconfirmed. Check Unity before making another change.",
            Self::Invalid => {
                "Unity returned an incomplete profile. Inspect Build Profiles in Unity."
            }
        }
    }
}

async fn check(scope: Scope) -> std::result::Result<Report, Issue> {
    let session = EditorSession::attach(&scope.root)
        .await
        .map_err(|_| Issue::Busy)?;
    if session.epoch.as_deref() != Some(&scope.epoch) {
        return Err(Issue::Changed);
    }
    if !session.supports("build_preflight") {
        return Err(Issue::Unsupported);
    }
    let value = session
        .request("build_preflight", json!({"target":scope.target.id()}))
        .await
        .map_err(|_| Issue::Busy)?;
    session.validate().map_err(|_| Issue::Changed)?;
    parse(&value, &scope).ok_or(Issue::Invalid)
}

#[derive(Default)]
pub(in crate::app::editor) struct Profile {
    #[cfg(debug_assertions)]
    pub(super) run_last: Option<super::run_last::Observer>,
    pub(super) chooser: Option<super::chooser::Chooser>,
    pub(super) settings: Option<super::diagnostics::Check>,
    pub(super) build_log: Option<super::history::Read>,
    #[cfg(debug_assertions)]
    pub(super) log_lab: Option<Arc<super::history::replay::Lab>>,
    #[cfg(debug_assertions)]
    pub(super) settings_lab: Option<Arc<super::diagnostics::replay::Lab>>,
    pub(super) follow_issue: bool,
    pub(super) scope: Option<Scope>,
    pub(super) detail: Detail,
    pub(super) dock_view: (Detail, usize),
    pub(super) request: Option<Arc<()>>,
    pub(super) report: Option<Report>,
    pub(super) issue: Option<Issue>,
    pub(super) page: usize,
    pub(super) review: Option<super::Order>,
    pub(super) all_slots: bool,
    pub(super) visit: order::Visit,
    pub(super) notice: Option<&'static str>,
}
impl Profile {
    fn accepts(&self, token: &Arc<()>, current: Option<&Scope>) -> bool {
        self.request
            .as_ref()
            .is_some_and(|key| Arc::ptr_eq(key, token))
            && self.scope.is_some()
            && self.scope.as_ref() == current
    }
}

impl Editor {
    pub(super) fn profile_scope(&self, root: &Path, target: BuildTarget) -> Option<Scope> {
        if !self.connected
            || !self.modern
            || self.state["playing"] != false
            || self.link.as_ref()?.root != root
        {
            return None;
        }
        let epoch = self.state["epoch"].as_str()?.to_owned();
        if epoch.is_empty() {
            return None;
        }
        Some(Scope {
            root: root.into(),
            target,
            epoch,
            head: self.repo.as_ref().and_then(|repo| repo.head.clone()),
            tree: self.state["treeRevision"].as_u64(),
            assets: self.state["assetRevision"].as_u64(),
            active: self.state["activeScene"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            dirty: self.state["dirty"] == true,
        })
    }
}

impl StudioApp {
    pub(super) fn current_profile_scope(&self) -> Option<Scope> {
        let root = self.output_root()?;
        let target = if let Some(studio) = self.backend.studio() {
            if studio.build_runner().is_some() || self.editor.lab.is_some() {
                return None;
            }
            self.ship.target?
        } else {
            self.editor.lab_target.unwrap_or_else(BuildTarget::host)
        };
        let target = if self.build_picker_open() {
            self.editor.profile_check.chooser.as_ref()?.target
        } else {
            target
        };
        self.editor.profile_scope(&root, target)
    }

    pub(super) fn inspect_profile(&mut self, expected: &Scope, follow_issue: bool, cx: &mut Context<Self>) {
        if self.tab != Tab::Ship
            || self.editor.busy
            || self.editor.drag.is_some()
            || self.current_profile_scope().as_ref() != Some(expected)
        {
            return;
        }
        let p = &mut self.editor.profile_check;
        if p.scope.as_ref() == Some(expected) && p.request.is_some() {
            return;
        }
        let token = Arc::new(());
        *p = Profile {
            chooser: p.chooser.take(),
            settings: p.settings.take(),
            build_log: p.build_log.take(),
            follow_issue,
            scope: Some(expected.clone()),
            request: Some(token.clone()),
            ..Default::default()
        };
        let operation = self.backend.rt.spawn(check(expected.clone()));
        cx.spawn(async move |this, cx| {
            let result = operation.await.unwrap_or(Err(Issue::Busy));
            let _ = this.update(cx, |s, cx| {
                let current = s.current_profile_scope();
                let profile = &mut s.editor.profile_check;
                let accept = profile.accepts(&token, current.as_ref());
                if !profile
                    .request
                    .as_ref()
                    .is_some_and(|key| Arc::ptr_eq(key, &token))
                {
                    return;
                }
                profile.request = None;
                match if accept { result } else { Err(Issue::Changed) } {
                    Ok(report) => profile.report = Some(report),
                    Err(issue) => profile.issue = Some(issue),
                }
                if std::mem::take(&mut profile.follow_issue) && accept && s.build_picker_open() {
                    s.reveal_build_issue(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn scope() -> Scope {
        Scope {
            root: "fixture".into(),
            target: BuildTarget::Webgl,
            epoch: "first".into(),
            head: Some("1".repeat(40)),
            tree: Some(7),
            assets: Some(9),
            active: "Assets/A.unity".into(),
            dirty: false,
        }
    }
    fn response() -> Value {
        json!({"schema":1,"target":"webgl","epoch":"first","module":true,"host":true,"disabled":3,
            "scenes":[{"index":0,"path":"Assets/Start.unity","found":true,"dirty":false},
                {"index":1,"path":"Packages/local/Map.unity","found":true,"dirty":true}]})
    }
    #[test]
    fn reject_wrong_project_target_epoch_or_delayed_completion() {
        let first = scope();
        let key = Arc::new(());
        let profile = Profile {
            scope: Some(first.clone()),
            request: Some(key.clone()),
            ..Default::default()
        };
        assert!(profile.accepts(&key, Some(&first)));
        assert!(!profile.accepts(&key, None));
        assert!(!profile.accepts(&Arc::new(()), Some(&first)));
        for next in [
            Scope {
                root: "other".into(),
                ..scope()
            },
            Scope {
                target: BuildTarget::Android,
                ..scope()
            },
            Scope {
                epoch: "other".into(),
                ..scope()
            },
            Scope {
                head: Some("2".repeat(40)),
                ..scope()
            },
            Scope {
                assets: Some(10),
                ..scope()
            },
            Scope {
                tree: Some(8),
                ..scope()
            },
            Scope {
                dirty: true,
                ..scope()
            },
        ] {
            assert!(!profile.accepts(&key, Some(&next)));
        }
        for (field, value) in [
            ("target", json!("macos")),
            ("epoch", json!("other")),
            ("schema", json!(2)),
            ("disabled", json!(-1)),
            ("module", json!(null)),
            ("host", json!("true")),
        ] {
            let mut v = response();
            v[field] = value;
            assert!(parse(&v, &first).is_none());
        }
    }
    #[test]
    fn scene_order_requires_bounded_project_relative_paths_and_explicit_flags() {
        let first = scope();
        let report = parse(&response(), &first).unwrap();
        assert_eq!(report.disabled, 3);
        assert_eq!(report.scenes[1].path, "Packages/local/Map.unity");
        for bad in [
            "../game/A.unity",
            "Assets/../private.unity",
            "Assets//A.unity",
            "/Users/demo/A.unity",
            "Assets/A.prefab",
            "Assets/a\\b.unity",
            "Assets/a\nb.unity",
            "C:/Private.unity",
            "",
        ] {
            let mut v = response();
            v["scenes"][0]["path"] = json!(bad);
            assert!(parse(&v, &first).is_none(), "{bad}");
        }
        for (field, value) in [
            ("index", json!(1)),
            ("found", json!("no")),
            ("dirty", json!(null)),
        ] {
            let mut v = response();
            v["scenes"][0][field] = value;
            assert!(parse(&v, &first).is_none());
        }
        let mut v = response();
        v["scenes"] = json!((0..257)
            .map(|i| json!({"index":i,"path":"Assets/Demo.unity","found":true,"dirty":false}))
            .collect::<Vec<_>>());
        assert!(parse(&v, &first).is_none());
    }
    #[test]
    fn first_blocker_links_to_the_problem_even_on_later_pages() {
        let target = BuildTarget::Webgl;
        let mut r = parse(&response(), &scope()).unwrap();
        assert!(first_issue(&r, target).unwrap().2.starts_with("Unsaved"));
        r.scenes[1].dirty = false;
        assert!(first_issue(&r, target).is_none());
        for i in 2..9 {
            r.scenes.push(Scene {
                path: format!("Assets/{i}.unity"),
                found: i != 8,
                dirty: i == 2,
            });
        }
        let first = first_issue(&r, target).unwrap();
        assert_eq!((first.0, first.1), (Detail::Scenes, 2));
        assert!(first.2.contains("8.unity"));
        r.module = false;
        assert_eq!(first_issue(&r, target).unwrap().0, Detail::Support);
        r.module = true;
        r.scenes.clear();
        assert!(first_issue(&r, target).unwrap().2.contains("Enable"));
        r.host = false;
        assert_eq!(
            first_issue(&r, BuildTarget::Ios).unwrap().0,
            Detail::Support
        );
    }
}

#[cfg(test)]
pub(super) fn test_scope() -> Scope { tests::scope() }
