//! Optional, operator-built NUnit review fixture. Only the signed verifier supplies
//! source. Projects and task output cannot register, modify or waive tests.
use super::*;
use crate::phone_assets::digest;
use std::io::Write;

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReviewFixture {
    idea: String,
    ancestor: String,
    receipt: i64,
    asset: String,
    destination: String,
    image: String,
    revision: i64,
    stage: String,
    fixture: String,
    class_name: String,
    cases: BTreeMap<String, (String, String)>,
    inputs: BTreeMap<String, String>,
    tasks: BTreeMap<String, String>,
    source: String,
}

fn local(path: &str) -> bool {
    !path.contains([':', '\\'])
        && path
            .split('/')
            .all(|s| !matches!(s, "" | "." | ".." | ".git"))
}

// Only a changed review bundle (or base policy) makes an existing check
// eligible again. Other workflows retain their normal one-shot retry key.
pub(in crate::engine) fn review_policy() -> (&'static str, &'static str) {
    static VERSION: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    let (id, key) = VERSION.get_or_init(|| {
        if let Some(raw) = option_env!("MAGS_REVIEW_TEST_BUNDLE") {
            if let Ok(pack) = serde_json::from_str::<ReviewFixture>(raw) {
                return (pack.idea, format!("{POLICY}/review/{}", digest(raw)));
            }
        }
        (String::new(), POLICY.to_owned())
    });
    (id, key)
}

pub(in crate::engine) fn policy_for(id: &str) -> &'static str {
    let (review, policy) = review_policy();
    if id == review {
        policy
    } else {
        POLICY
    }
}

impl ReviewFixture {
    pub(super) fn for_final(
        studio: &Studio,
        id: &str,
        bp: &crate::blueprint::FeatureBlueprint,
        head: &str,
        required: &mut Required,
    ) -> Result<()> {
        if id != review_policy().0 {
            return Ok(());
        }
        let Some(json) = option_env!("MAGS_REVIEW_TEST_BUNDLE") else {
            return Ok(());
        };
        let this: Self = serde_json::from_str(json)?;
        if this.idea != id {
            return Ok(());
        }
        let current = studio.db.tasks(id)?;
        ensure!(
            current.len() == this.tasks.len()
                && current.iter().all(|(task, _, summary)| {
                    task.status == TaskStatus::Done
                        && summary
                            .as_ref()
                            .is_some_and(|s| this.tasks.get(&task.id) == Some(&digest(s)))
                }),
            "Reviewed tasks changed"
        );
        let reviews: Vec<_> = studio
            .db
            .review_items(None)?
            .into_iter()
            .filter(|i| i.idea_id == id)
            .collect();
        let [r] = reviews.as_slice() else {
            bail!("Expected a single imported review")
        };
        ensure!(
            r.id == this.receipt
                && r.status == crate::db::ReviewStatus::Imported
                && r.auto_pass
                && r.asset_id.as_deref() == Some(&this.asset)
                && r.sha256 == this.image
                && r.revision == this.revision
                && r.path == this.stage
                && r.destination.as_deref() == Some(&this.destination)
                && r.kind == crate::blueprint::AssetKind::Ui
                && r.role == Role::UiDesign2d,
            "Imported artwork review changed"
        );
        let repo = Repository::open(&studio.paths.root)?;
        let oid = head.parse()?;
        let tree = repo.find_commit(oid)?.tree()?;
        ensure!(
            repo.graph_descendant_of(oid, this.ancestor.parse()?)?,
            "Missing scale prerequisite"
        );
        for (p, h) in &this.inputs {
            let entry = tree.get_path(Path::new(p))?;
            ensure!(
                local(p)
                    && entry.filemode() == 0o100644
                    && digest(std::str::from_utf8(repo.find_blob(entry.id())?.content())?) == *h,
                "Reviewed evidence changed at {p}"
            );
        }
        let art = tree.get_path(Path::new(&this.destination))?;
        let pointer = repo.find_blob(art.id())?;
        ensure!(
            art.filemode() == 0o100644
                && std::str::from_utf8(pointer.content())?
                    .lines()
                    .any(|l| l == format!("oid sha256:{}", this.image)),
            "Different accepted image"
        );
        this.bind(&bp.test_plan, required)?;
        required.review = Some(this);
        Ok(())
    }

    fn bind(&self, tests: &[crate::blueprint::TestSpec], required: &mut Required) -> Result<()> {
        ensure!(
            !self.cases.is_empty()
                && tests.len() == self.cases.len()
                && local(&self.fixture)
                && self.fixture.starts_with("Assets/")
                && self.fixture.contains("/Tests/EditMode/")
                && self.fixture.ends_with(".cs"),
            "Invalid review suite"
        );
        let titles: BTreeSet<_> = self.cases.keys().cloned().collect();
        ensure!(
            required.names.get("edit-mode") == Some(&titles),
            "Unexpected review coverage"
        );
        let mut methods = BTreeSet::new();
        for t in tests {
            let (pin, method) = self.cases.get(&t.name).context("Unknown review title")?;
            ensure!(
                t.kind == "edit-mode"
                    && *pin == digest(&t.asserts)
                    && !method.is_empty()
                    && method
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && methods.insert(format!("{}.{}", self.class_name, method)),
                "Changed assertion or duplicate test identity"
            );
        }
        required.names.insert("edit-mode".into(), methods);
        required.full_suites.insert("edit-mode".into());
        Ok(())
    }

    pub(super) fn install(
        &self,
        project: &Path,
        head: &str,
        dir: &Path,
        files: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        ensure!(
            files.get(&self.destination) == Some(&self.image),
            "Exported artwork changed"
        );
        let repo = Repository::open(project)?;
        let tree = repo.find_commit(head.parse()?)?.tree()?;
        let mut write = |path: &str, bytes: &[u8]| -> Result<()> {
            ensure!(
                local(path) && !files.contains_key(path),
                "Review fixture path collision"
            );
            let target = dir.join(path);
            fs::create_dir_all(target.parent().unwrap())?;
            std::fs::File::create_new(&target)?.write_all(bytes)?;
            files.insert(path.into(), review::sha256_file(&target)?);
            Ok(())
        };
        for p in self.inputs.keys().filter(|p| p.starts_with("Docs/")) {
            let blob = repo.find_blob(tree.get_path(Path::new(p))?.id())?;
            write(p, blob.content())?;
        }
        write(&self.fixture, self.source.as_bytes())?;
        let guid = digest(&self.source);
        write(
            &format!("{}.meta", self.fixture),
            format!("fileFormatVersion: 2\nguid: {}\n", &guid[..32]).as_bytes(),
        )?;
        for (p, h) in &self.inputs {
            ensure!(files.get(p) == Some(h), "Missing review input {p}");
        }
        Ok(())
    }

    pub(super) fn check_titles(&self, xml: &str) -> Result<()> {
        let doc = roxmltree::Document::parse(xml)?;
        for (title, (_, method)) in &self.cases {
            let matches: Vec<_> = doc
                .descendants()
                .filter(|c| {
                    c.has_tag_name("test-case")
                        && (c.attribute("name") == Some(title)
                            || (c.attribute("classname") == Some(&self.class_name)
                                && c.attribute("methodname") == Some(method)))
                })
                .collect();
            let [case] = matches.as_slice() else {
                bail!("Review must run exactly once: {title}")
            };
            ensure!(
                case.attribute("name") == Some(title)
                    && case.attribute("methodname") == Some(method)
                    && case.attribute("classname") == Some(&self.class_name)
                    && case.attribute("result") == Some("Passed"),
                "Missing passing review method for {title}"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blueprint::TestSpec;
    fn setup() -> (ReviewFixture, Vec<TestSpec>, Required) {
        let title = "Check a reviewed shape";
        let spec = TestSpec {
            name: title.into(),
            kind: "edit-mode".into(),
            asserts: "Measure both axes".into(),
        };
        let mut required = Required::default();
        required
            .names
            .insert("edit-mode".into(), BTreeSet::from([title.into()]));
        let fixture=serde_json::from_value(serde_json::json!({
            "idea":"review","ancestor":"abc","receipt":1,"asset":"icon","destination":"Assets/Icon.png",
            "image":"pin","revision":1,"stage":"_Staging/icon","fixture":"Assets/Tests/EditMode/Review.cs",
            "className":"Art.Review","cases":{(title):[digest(&spec.asserts),"Measure"]},
            "inputs":{},"tasks":{},"source":"// example"
        })).unwrap();
        (fixture, vec![spec], required)
    }
    const PASS: &str = r#"<test-case result="Passed" classname="Art.Review" methodname="Measure" name="Check a reviewed shape"/>"#;

    #[test]
    fn titles_require_a_unique_passing_method_and_matching_class() {
        let (fixture, _, _) = setup();
        assert_eq!(policy_for("unrelated-workflow"), POLICY);
        fixture.check_titles(PASS).unwrap();
        for invalid in [
            PASS.replace("shape", "other"),
            PASS.replace("Art.Review", "Fake.Review"),
            PASS.replace("Measure", "Wrong"),
            PASS.replace("Passed", "Skipped"),
            PASS.replace("Passed", "Failed"),
            format!("<suite>{PASS}{PASS}</suite>"),
            "<suite/>".into(),
        ] {
            assert!(fixture.check_titles(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn binding_preserves_exact_assertions_and_scope() {
        let (fixture, mut tests, mut req) = setup();
        fixture.bind(&tests, &mut req).unwrap();
        assert!(req.names["edit-mode"].contains("Art.Review.Measure"));
        let (_, _, mut req) = setup();
        tests[0].asserts.push('!');
        assert!(fixture.bind(&tests, &mut req).is_err());
        assert!(fixture.bind(&[], &mut req).is_err());
        let (mut fixture, tests, mut req) = setup();
        fixture.fixture = "Assets/Tests/EditMode/../Editor/Review.cs".into();
        assert!(fixture.bind(&tests, &mut req).is_err());
    }

    #[test]
    fn reject_shared_methods_and_changed_art_before_writes() {
        let (mut fixture, mut tests, mut req) = setup();
        let mut second = tests[0].clone();
        second.name = "Another title".into();
        fixture.cases.insert(
            second.name.clone(),
            (digest(&second.asserts), "Measure".into()),
        );
        req.names
            .get_mut("edit-mode")
            .unwrap()
            .insert(second.name.clone());
        tests.push(second);
        assert!(fixture.bind(&tests, &mut req).is_err());
        let dir = tempfile::tempdir().unwrap();
        let mut files = BTreeMap::from([(fixture.destination.clone(), "altered".into())]);
        let err = fixture
            .install(dir.path(), "HEAD", dir.path(), &mut files)
            .unwrap_err();
        assert!(err.to_string().contains("artwork changed"));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
