use super::checks::*;
use super::*;
use crate::worktree::tests::init_repo;
use crate::worktree::{commit_all, git};

const DAY: i64 = 86_400_000;

fn fake_inputs() -> ReleaseInputs {
    let now = 100 * DAY;
    ReleaseInputs {
        now_ms: now,
        version: Some("1.2.0".into()),
        tests: Some(TestsRun { at_ms: now - DAY, passed: 40, failed: 0, skipped: 1, mode: "EditMode".into() }),
        compile: Some(Cached { at_ms: now - DAY, value: 0 }),
        golden_configured: true,
        golden: Some(GoldenSummary { at_ms: now - DAY, blocking: 0, views: 6, summary: "6 view(s) · 6 pass".into() }),
        soak: vec![SoakSummary { id: "s1".into(), at_ms: now - 2 * DAY, high: 0, medium: 0, crashed: false }],
        perf: vec![PerfScene { scene: "Assets/Main.unity".into(), at_ms: now - DAY, p95_ms: Some(12.0), pass: true, alert: None }],
        builds: vec![BuildSummary { target: "windows64".into(), at_ms: now - DAY, ok: true, size_bytes: Some(100_000_000), previous_median: Some(98_000_000.0) }],
        license: Some(Cached { at_ms: now - DAY, value: Counts::default() }),
        accessibility: Some(Cached { at_ms: now - DAY, value: Counts::default() }),
        crashes: None,
        save_configured: true,
        save: Some(Cached { at_ms: now - DAY, value: vec![] }),
        locales: vec!["fr".into()],
        localization: Some(Cached { at_ms: now - DAY, value: vec![LocaleState { locale: "fr".into(), missing: 0, total: 30 }] }),
        publish: PublishState { itch: true, steam: false },
        code_health: Some(Cached { at_ms: now - DAY, value: Counts::default() }),
        architecture_configured: true,
        architecture: Some(Cached { at_ms: now - DAY, value: Counts::default() }),
        coverage: Some(Cached { at_ms: now - DAY, value: Counts::default() }),
    }
}

fn status(c: &Checklist, id: &str) -> CheckStatus {
    c.items.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("{id} missing")).status
}

#[test]
fn all_green_is_go_and_every_check_is_listed() {
    let c = evaluate(&fake_inputs(), &ReleaseSettings::default());
    assert_eq!(c.verdict, Verdict::Go, "{:#?}", c.items.iter().filter(|i| i.status != CheckStatus::Pass).collect::<Vec<_>>());
    assert_eq!(c.items.len(), CHECK_IDS.len());
    for id in CHECK_IDS {
        assert!(c.items.iter().any(|i| i.id == *id), "{id}");
    }
    assert!(c.summary().starts_with("GO — 15 pass"));
}

#[test]
fn failures_and_warnings_drive_the_verdict() {
    let s = ReleaseSettings::default();
    let mut i = fake_inputs();
    i.tests.as_mut().unwrap().failed = 2;
    let c = evaluate(&i, &s);
    assert_eq!((status(&c, "tests"), c.verdict), (CheckStatus::Fail, Verdict::NoGo));

    let mut i = fake_inputs();
    i.tests.as_mut().unwrap().at_ms = i.now_ms - 30 * DAY;
    let c = evaluate(&i, &s);
    assert_eq!((status(&c, "tests"), c.verdict), (CheckStatus::Warn, Verdict::GoWithWarnings), "stale test run");

    let mut i = fake_inputs();
    i.golden.as_mut().unwrap().blocking = 1;
    assert_eq!(status(&evaluate(&i, &s), "golden"), CheckStatus::Fail);
    i.golden_configured = false;
    assert_eq!(status(&evaluate(&i, &s), "golden"), CheckStatus::NotConfigured);

    let mut i = fake_inputs();
    i.soak[0].high = 1;
    assert_eq!(status(&evaluate(&i, &s), "soak"), CheckStatus::Fail);
    i.soak[0].at_ms = i.now_ms - 40 * DAY;
    assert_eq!(status(&evaluate(&i, &s), "soak"), CheckStatus::Warn, "old findings don't block, but there's no recent run");

    let mut i = fake_inputs();
    i.perf[0].p95_ms = Some(25.0);
    assert_eq!(status(&evaluate(&i, &s), "perf"), CheckStatus::Fail);
    let mut i = fake_inputs();
    i.perf[0].alert = Some("p95 +30%".into());
    assert_eq!(status(&evaluate(&i, &s), "perf"), CheckStatus::Warn);

    let mut i = fake_inputs();
    i.builds[0].size_bytes = Some(150_000_000);
    let c = evaluate(&i, &s);
    assert_eq!(status(&c, "build-size"), CheckStatus::Warn);
    assert!(c.items.iter().any(|x| x.id == "build-size" && x.detail.contains("53%")), "{:?}", c.items);
    i.builds[0].ok = false;
    assert_eq!(status(&evaluate(&i, &s), "build-size"), CheckStatus::Fail);

    let mut i = fake_inputs();
    i.license.as_mut().unwrap().value.errors = 1;
    assert_eq!(status(&evaluate(&i, &s), "license"), CheckStatus::Fail);
    i.license = None;
    assert_eq!(status(&evaluate(&i, &s), "license"), CheckStatus::Warn, "never audited");

    let mut i = fake_inputs();
    i.crashes = Some(CrashSummary { open: 2, in_this_version: 0, newest_ms: Some(i.now_ms) });
    assert_eq!(status(&evaluate(&i, &s), "crashes"), CheckStatus::Warn);
    i.crashes = Some(CrashSummary { open: 2, in_this_version: 1, newest_ms: Some(i.now_ms) });
    assert_eq!(status(&evaluate(&i, &s), "crashes"), CheckStatus::Fail);

    let mut i = fake_inputs();
    i.save.as_mut().unwrap().value = vec!["save-data: no ISaveMigration upgrades v1 → v2".into()];
    assert_eq!(status(&evaluate(&i, &s), "save-compat"), CheckStatus::Fail);

    let mut i = fake_inputs();
    i.localization.as_mut().unwrap().value[0].missing = 4;
    assert_eq!(status(&evaluate(&i, &s), "localization"), CheckStatus::Warn);
    i.locales.clear();
    assert_eq!(status(&evaluate(&i, &s), "localization"), CheckStatus::NotConfigured);

    let mut i = fake_inputs();
    i.publish = PublishState::default();
    assert_eq!(status(&evaluate(&i, &s), "publish"), CheckStatus::Warn);
    let relaxed = ReleaseSettings { require_publish_settings: false, ..Default::default() };
    assert_eq!(status(&evaluate(&i, &relaxed), "publish"), CheckStatus::NotConfigured);
}

#[test]
fn disabled_checks_are_dropped() {
    let mut i = fake_inputs();
    i.tests.as_mut().unwrap().failed = 1;
    let s = ReleaseSettings { disabled: vec!["tests".into()], ..Default::default() };
    let c = evaluate(&i, &s);
    assert!(c.items.iter().all(|x| x.id != "tests"));
    assert_eq!(c.verdict, Verdict::Go);
}

#[test]
fn checklist_json_and_ages() {
    let i = fake_inputs();
    let c = evaluate(&i, &ReleaseSettings::default());
    let j = c.to_json(i.now_ms);
    assert_eq!(j["verdict"], "go");
    assert_eq!(j["items"][0]["age"], "24 h ago");
    assert_eq!(age_label(1000, 0), "just now");
    assert_eq!(age_label(10 * 60_000, 0), "10 min ago");
    assert_eq!(age_label(3 * DAY, 0), "3 d ago");
}

#[test]
fn semver_parse_bump_and_order() {
    let v = Version::parse("v1.2.3").unwrap();
    assert_eq!(v.to_string(), "1.2.3");
    assert_eq!(v.bump(Bump::Patch).to_string(), "1.2.4");
    assert_eq!(v.bump(Bump::Minor).to_string(), "1.3.0");
    assert_eq!(v.bump(Bump::Major).to_string(), "2.0.0");
    assert_eq!(Version::parse("1.2").unwrap().to_string(), "1.2.0");
    assert_eq!(Version::parse("0.9.0-beta.2+build7").unwrap().to_string(), "0.9.0-beta.2");
    assert_eq!(Version::parse("1.0.0-rc.1").unwrap().bump(Bump::Patch).to_string(), "1.0.0", "a pre-release patch-bumps to its release");
    for bad in ["", "a.b", "1..2", "1.2.3.4", "1.2.-1", "1.2.3-", "1.2.3-be ta"] {
        assert!(Version::parse(bad).is_none(), "{bad}");
    }
    let mut vs: Vec<Version> = ["1.0.0", "1.0.0-rc.1", "0.9.9", "1.10.0", "1.2.0"].iter().map(|s| Version::parse(s).unwrap()).collect();
    vs.sort_by(cmp_versions);
    assert_eq!(vs.iter().map(|v| v.to_string()).collect::<Vec<_>>(), ["0.9.9", "1.0.0-rc.1", "1.0.0", "1.2.0", "1.10.0"]);
    assert_eq!(v.tag(), "v1.2.3");
}

const PROJECT_SETTINGS: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Sky\n  bundleVersion: 1.4.2\n  AndroidBundleVersionCode: 7\n  buildNumber:\n    Standalone: 0\n    iPhone: 12\n    tvOS: 0\n  overrideDefaultApplicationIdentifier: 0\n";

#[test]
fn player_version_read_write_and_bump() {
    let v = parse_player_version(PROJECT_SETTINGS);
    assert_eq!(v, PlayerVersion { bundle_version: Some("1.4.2".into()), android_version_code: Some(7), ios_build_number: Some("12".into()) });
    let b = bumped(&v, Bump::Minor);
    assert_eq!(b, PlayerVersion { bundle_version: Some("1.5.0".into()), android_version_code: Some(8), ios_build_number: Some("13".into()) });
    let out = write_player_version(PROJECT_SETTINGS, &b).unwrap();
    assert_eq!(parse_player_version(&out), b);
    assert!(out.contains("    Standalone: 0\n    iPhone: 13\n    tvOS: 0\n  overrideDefaultApplicationIdentifier: 0\n"), "{out}");
    // only the version
    let only = write_player_version(PROJECT_SETTINGS, &PlayerVersion { bundle_version: Some("2.0.0".into()), ..Default::default() }).unwrap();
    assert_eq!(parse_player_version(&only).android_version_code, Some(7));
    // CRLF line endings survive
    let crlf = PROJECT_SETTINGS.replace('\n', "\r\n");
    let out = write_player_version(&crlf, &b).unwrap();
    assert!(out.contains("  bundleVersion: 1.5.0\r\n") && out.matches("\r\n").count() == crlf.matches("\r\n").count());
    assert!(write_player_version(PROJECT_SETTINGS, &PlayerVersion { bundle_version: Some("1 2".into()), ..Default::default() }).is_err());
    assert!(write_player_version("PlayerSettings:\n", &PlayerVersion { bundle_version: Some("1.0.0".into()), ..Default::default() }).is_err(), "no line to replace");
    // a project without a version yet starts at 0.1.0
    assert_eq!(bumped(&PlayerVersion::default(), Bump::Patch).bundle_version.as_deref(), Some("0.1.0"));
}

fn commit(dir: &Path, file: &str, msg: &str) -> String {
    std::fs::write(dir.join(file), msg).unwrap();
    commit_all(dir, msg).unwrap();
    git(dir, &["rev-parse", "HEAD"]).unwrap().trim().to_owned()
}

#[test]
fn tags_notes_release_and_hotfix_on_a_real_repo() {
    let repo = init_repo();
    let root = repo.path();
    git(root, &["config", "user.name", "Test"]).unwrap();
    git(root, &["config", "user.email", "test@example.com"]).unwrap();
    git(root, &["tag", "-a", "v1.0.0", "-m", "Release 1.0.0"]).unwrap();
    git(root, &["tag", "not-a-release"]).unwrap();
    let fix = commit(root, "fix.txt", "Fix the jump bug");
    let _feat = commit(root, "feat.txt", "Add double jump");

    let tags = release_tags(root);
    assert_eq!(tags.len(), 1, "{tags:?}");
    assert_eq!(tags[0].tag, "v1.0.0");
    assert_eq!(latest_tag(root).unwrap().tag, "v1.0.0");

    let commits = commits_since(root, Some("v1.0.0"), "HEAD", 50).unwrap();
    assert_eq!(commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["Add double jump", "Fix the jump bug"]);
    let n = notes("1.1.0", "2026-12-11", &[], &commits);
    assert!(n.starts_with("## 1.1.0 — 2026-12-11\n\n- Fix the jump bug\n- Add double jump\n"), "{n}");
    let f = vec![crate::publish::MergedFeature { idea: "idea-1".into(), title: "Double jump".into(), commit: "abc".into(), at_ms: 5 }];
    assert!(notes("1.1.0", "2026-12-11", &features_since(&f, 0), &commits).contains("Double jump"));
    assert!(features_since(&f, 10).is_empty());

    // release plan + create
    let c = evaluate(&fake_inputs(), &ReleaseSettings::default());
    let p = plan(root, "1.1.0", vec!["windows64".into()], "notes".into(), &c);
    assert!(p.can_create(), "{:?}", p.errors);
    assert_eq!((p.tag.as_str(), p.branch.as_str(), p.previous_tag.as_deref()), ("v1.1.0", "release/1.1.0", Some("v1.0.0")));
    assert!(p.steps().iter().any(|s| s.contains("nothing is pushed")));
    create(root, &p).unwrap();
    assert!(git(root, &["rev-parse", "--verify", "refs/tags/v1.1.0"]).is_ok());
    assert_eq!(git(root, &["cat-file", "-t", "v1.1.0"]).unwrap().trim(), "tag", "annotated");
    assert!(git(root, &["rev-parse", "--verify", "refs/heads/release/1.1.0"]).is_ok());
    let again = plan(root, "1.1.0", vec![], String::new(), &c);
    assert!(again.errors.iter().any(|e| e.contains("already exists")), "{:?}", again.errors);
    assert!(plan(root, "one", vec![], String::new(), &c).errors.iter().any(|e| e.contains("semantic version")));
    std::fs::write(root.join("fix.txt"), "dirty").unwrap();
    assert!(plan(root, "1.2.0", vec![], String::new(), &c).errors.iter().any(|e| e.contains("uncommitted")));
    git(root, &["checkout", "--", "fix.txt"]).unwrap();

    // hotfix from v1.0.0 picking only the fix
    let cands = commits_since(root, Some("v1.0.0"), "HEAD", 50).unwrap();
    let hp = hotfix_plan(root, "v1.0.0", &[fix[..8].to_owned()], &cands);
    assert!(hp.errors.is_empty(), "{:?}", hp.errors);
    assert_eq!((hp.version.as_str(), hp.branch.as_str(), hp.picks.len()), ("1.0.1", "hotfix/1.0.1", 1));
    let head_before = git(root, &["rev-parse", "HEAD"]).unwrap();
    let tip = create_hotfix(root, &hp).unwrap();
    assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap(), head_before, "the user's checkout is untouched");
    assert_eq!(git(root, &["rev-parse", "hotfix/1.0.1"]).unwrap().trim(), tip);
    let files = git(root, &["ls-tree", "--name-only", "hotfix/1.0.1"]).unwrap();
    assert!(files.contains("fix.txt") && !files.contains("feat.txt"), "{files}");
    assert!(!root.join(HOTFIX_DIR).join("hotfix-1.0.1").exists(), "temp worktree removed");
    assert!(git(root, &["log", "-1", "--format=%B", "hotfix/1.0.1"]).unwrap().contains("cherry picked from commit"));

    let bad = hotfix_plan(root, "v9.9.9", &["deadbeef".into()], &cands);
    assert!(bad.errors.iter().any(|e| e.contains("does not exist")) && bad.errors.iter().any(|e| e.contains("not a commit after")));
    assert!(hotfix_plan(root, "v1.0.0", &[], &cands).errors.iter().any(|e| e.contains("already exists")), "branch exists now");
}

#[test]
fn hotfix_conflict_rolls_back() {
    let repo = init_repo();
    let root = repo.path();
    git(root, &["config", "user.name", "Test"]).unwrap();
    git(root, &["config", "user.email", "test@example.com"]).unwrap();
    commit(root, "a.txt", "one");
    git(root, &["tag", "-a", "v1.0.0", "-m", "r"]).unwrap();
    commit(root, "a.txt", "two");
    let c3 = commit(root, "a.txt", "three"); // depends on "two" → conflicts on v1.0.0
    let cands = commits_since(root, Some("v1.0.0"), "HEAD", 50).unwrap();
    let hp = hotfix_plan(root, "v1.0.0", &[c3], &cands);
    let e = create_hotfix(root, &hp).unwrap_err().to_string();
    assert!(e.contains("conflicts"), "{e}");
    assert!(git(root, &["rev-parse", "--verify", "--quiet", "refs/heads/hotfix/1.0.1"]).is_err(), "branch rolled back");
}

#[test]
fn refs_and_tag_list_parsing() {
    assert!(valid_ref_part("release/1.2.0") && !valid_ref_part("release/../x") && !valid_ref_part("a b") && !valid_ref_part("x.lock"));
    let tags = parse_tag_list("v1.0.0|abc123|def456|1700000000\nv1.2.0||fff000|1700000100\nnightly||aaa|1\nv0.9.0-rc.1|bbb|ccc|5\n");
    assert_eq!(tags.iter().map(|t| t.tag.as_str()).collect::<Vec<_>>(), ["v1.2.0", "v1.0.0", "v0.9.0-rc.1"]);
    assert_eq!(tags[1].commit, "abc123", "annotated tags peel to their commit");
    assert_eq!(tags[0].commit, "fff000");
    assert_eq!(tags[0].at_ms, 1_700_000_100_000);
}

#[test]
fn gather_reads_cached_answers_and_telemetry() {
    let t = tempfile::tempdir().unwrap();
    let db = Db::open(&t.path().join("studio.db")).unwrap();
    record_tests(&db, None, None, "EditMode", &serde_json::json!({"passed": 12, "failed": 1, "skipped": 0}));
    record_compile(&db, None, None, &serde_json::json!({"errors": [], "warnings": []}));
    store_cached(&db, "license", &Counts { errors: 0, warnings: 2, note: String::new() }).unwrap();
    let i = gather(t.path(), &db, Some("1.0.0".into()));
    assert_eq!(i.tests.as_ref().map(|t| (t.passed, t.failed)), Some((12, 1)));
    assert_eq!(i.compile.as_ref().map(|c| c.value), Some(0));
    assert_eq!(i.license.as_ref().map(|c| c.value.warnings), Some(2));
    assert!(!i.golden_configured && !i.save_configured && !i.architecture_configured);
    let c = evaluate(&i, &ReleaseSettings::default());
    assert_eq!(status(&c, "tests"), CheckStatus::Fail);
    assert_eq!(status(&c, "license"), CheckStatus::Warn);
    assert!(run_offline(t.path(), &db, "nope").is_err());
    run_offline(t.path(), &db, "license").unwrap();
    assert!(load_cached::<Counts>(&db, "license").is_some());
}

use crate::db::Db;
use std::path::Path;
