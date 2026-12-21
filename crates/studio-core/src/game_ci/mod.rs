//! CI/CD for the **user's game repository**: generates GitHub Actions workflows that test and
//! build the Unity project with GameCI (<https://game.ci>, docs "v4 (current)", read Dec 2026).
//!
//! * `.github/workflows/game-ci.yml` — on pushes to the configured branches, pull requests and
//!   manual runs: EditMode + PlayMode tests (`game-ci/unity-test-runner`, Linux runner — GameCI
//!   tests only run on Linux hosts), then a build matrix of the project's targets
//!   (`game-ci/unity-builder`), `Library/` cached by a hash of `Assets/`, `Packages/` and
//!   `ProjectSettings/`, builds uploaded as artifacts.
//! * `.github/workflows/game-release.yml` (optional) — on `v*` tags: build every target, attach
//!   zips to a GitHub Release (`gh release create`, preinstalled on runners — no third-party
//!   release action) and, optionally, push to itch.io with butler (pinned version, SHA-256
//!   checked in the job). Steam uploads stay manual (Ship tab): steamcmd needs an interactive
//!   Steam Guard login.
//!
//! **Security** (builder-security policy):
//! * The studio never sees the user's Unity account password, serial or license file. The
//!   workflows read GitHub secrets the user adds themselves — Personal license:
//!   `UNITY_LICENSE` (contents of `Unity_lic.ulf`), `UNITY_EMAIL`, `UNITY_PASSWORD`;
//!   Plus/Pro: `UNITY_SERIAL`, `UNITY_EMAIL`, `UNITY_PASSWORD` (GameCI activation docs).
//!   "Set secret…" opens a terminal running `gh secret set NAME --repo owner/name`, so the value
//!   is typed into gh's own prompt, never into the studio.
//! * Every third-party action is pinned by full commit SHA (tag kept as a comment; resolved with
//!   `git ls-remote`, Dec 2026). Workflows default to `permissions: contents: read`; only the
//!   release job gets `contents: write`, only the optional test check run gets `checks: write`.
//! * No `pull_request_target`. GitHub does not pass repository secrets to workflows triggered by
//!   pull requests from forks, so Unity jobs are skipped for fork PRs (`if:` guard) instead of
//!   failing activation; secrets never reach fork code.

pub mod yaml;

use crate::build_targets::BuildTarget;
use crate::capabilities::ProjectCapabilities;
use crate::project_settings::ItchSettings;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use yaml::{map, s, seq, Y};

pub const WORKFLOW_PATH: &str = ".github/workflows/game-ci.yml";
pub const RELEASE_PATH: &str = ".github/workflows/game-release.yml";
pub const WORKFLOW_FILE: &str = "game-ci.yml";

/// A third-party action pinned to a full commit SHA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionPin {
    pub repo: &'static str,
    pub tag: &'static str,
    pub sha: &'static str,
}

impl ActionPin {
    pub fn uses(&self) -> Y {
        Y::Commented(Box::new(s(format!("{}@{}", self.repo, self.sha))), self.tag.into())
    }
}

// Resolved with `git ls-remote --tags https://github.com/<repo>` (Dec 2026); all lightweight tags,
// so the SHA is the tagged commit. GameCI docs pin `@v4` for unity-builder / unity-test-runner.
pub const CHECKOUT: ActionPin = ActionPin { repo: "actions/checkout", tag: "v6.1.0", sha: "d23441a48e516b6c34aea4fa41551a30e30af803" };
pub const CACHE: ActionPin = ActionPin { repo: "actions/cache", tag: "v5.1.0", sha: "caa296126883cff596d87d8935842f9db880ef25" };
pub const UPLOAD_ARTIFACT: ActionPin = ActionPin { repo: "actions/upload-artifact", tag: "v7.0.2", sha: "cf430e030ddbb5b0abf93d22962f4752f3646cd9" };
pub const DOWNLOAD_ARTIFACT: ActionPin = ActionPin { repo: "actions/download-artifact", tag: "v8.0.2", sha: "9000827ccba6bdab643e8b6fd33ac0654aef8333" };
pub const UNITY_BUILDER: ActionPin = ActionPin { repo: "game-ci/unity-builder", tag: "v4.8.2", sha: "4423ee75828dff56037d1d1cfdac6b68e3a6ba00" };
pub const UNITY_TEST_RUNNER: ActionPin = ActionPin { repo: "game-ci/unity-test-runner", tag: "v4.4.1", sha: "bc6f9fd0366fedf9f18b938c5e7a8e9d9714269a" };
pub const FREE_DISK_SPACE: ActionPin = ActionPin { repo: "jlumbroso/free-disk-space", tag: "v1.3.1", sha: "54081f138730dfa15788a46383842cd2f914a1be" };
pub const PINS: [ActionPin; 7] = [CHECKOUT, CACHE, UPLOAD_ARTIFACT, DOWNLOAD_ARTIFACT, UNITY_BUILDER, UNITY_TEST_RUNNER, FREE_DISK_SPACE];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LicenseKind {
    /// Free Personal license: `UNITY_LICENSE` (.ulf contents) + email + password.
    #[default]
    Personal,
    /// Plus / Pro: `UNITY_SERIAL` + email + password.
    Pro,
    /// Floating license from the user's own license server (`unityLicensingServer`).
    Server,
}

impl LicenseKind {
    pub fn label(self) -> &'static str {
        match self {
            LicenseKind::Personal => "Personal (free)",
            LicenseKind::Pro => "Plus / Pro (serial)",
            LicenseKind::Server => "License server",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TestMode {
    #[default]
    All,
    EditMode,
    PlayMode,
}

impl TestMode {
    fn input(self) -> &'static str {
        match self {
            TestMode::All => "All",
            TestMode::EditMode => "EditMode",
            TestMode::PlayMode => "PlayMode",
        }
    }
}

/// `[game_ci]` in `.gamedev-agent/project.toml` (no secrets — only names of GitHub secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameCiSettings {
    /// Build target ids (`windows64`, `macos`, `linux64`, `android`, `ios`, `webgl`).
    pub targets: Vec<String>,
    pub license: LicenseKind,
    /// `unityLicensingServer` URL when `license = "server"`.
    pub license_server: String,
    pub tests: bool,
    pub test_mode: TestMode,
    /// Publish test results as a GitHub check run (needs `checks: write` on the test job).
    pub checks: bool,
    /// IL2CPP builds need a runner of the same OS (Windows → windows-2022, macOS → macos-latest).
    /// `None`: read `scriptingBackend` from ProjectSettings.
    pub il2cpp: Option<bool>,
    /// Git LFS checkout + `.git/lfs` cache. `None`: detect from `.gitattributes`.
    pub lfs: Option<bool>,
    /// Branches whose pushes run CI (pull requests always do).
    pub branches: Vec<String>,
    /// Unity project folder inside the repository (empty = repository root).
    pub project_path: String,
    /// Tag-triggered release workflow (GitHub Release with zipped builds).
    pub release: bool,
    /// Push release builds to itch.io (needs `[publish.itch]` and the `BUTLER_API_KEY` secret).
    pub itch: bool,
    /// Sign Android builds in CI from `ANDROID_KEYSTORE_*` secrets.
    pub android_signing: bool,
    pub retention_days: u32,
}

impl Default for GameCiSettings {
    fn default() -> Self {
        Self {
            targets: vec![],
            license: LicenseKind::Personal,
            license_server: String::new(),
            tests: true,
            test_mode: TestMode::All,
            checks: false,
            il2cpp: None,
            lfs: None,
            branches: vec!["main".into()],
            project_path: String::new(),
            release: false,
            itch: false,
            android_signing: false,
            retention_days: 14,
        }
    }
}

fn safe_ref(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./*".contains(c))
}

impl GameCiSettings {
    pub const TABLE: &'static str = "game_ci";

    pub fn load(root: &Path) -> Self {
        ProjectCapabilities::feature(root, Self::TABLE)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        ProjectCapabilities::set_feature(root, Self::TABLE, self)
    }

    pub fn build_targets(&self) -> Vec<BuildTarget> {
        let mut v: Vec<BuildTarget> = self.targets.iter().filter_map(|t| BuildTarget::parse(t)).collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn validate(&self) -> Result<()> {
        for t in &self.targets {
            if BuildTarget::parse(t).is_none() {
                bail!("[game_ci] targets: unknown build target `{t}`");
            }
        }
        for b in &self.branches {
            if !safe_ref(b) {
                bail!("[game_ci] branches: `{b}` is not a plain branch name or pattern");
            }
        }
        let p = &self.project_path;
        if !p.is_empty() && (p.starts_with('/') || p.contains('\\') || p.split('/').any(|c| c == ".." || c.is_empty()) || !safe_ref(p) || p.contains('*')) {
            bail!("[game_ci] project_path must be a relative folder like `game` (got `{p}`)");
        }
        if self.license == LicenseKind::Server {
            let u = self.license_server.trim();
            if !(u.starts_with("https://") || u.starts_with("http://")) || u.chars().any(|c| c.is_whitespace() || "'\"`$\\".contains(c)) {
                bail!("[game_ci] license_server must be the http(s) URL of your Unity license server");
            }
        }
        if !(1..=90).contains(&self.retention_days) {
            bail!("[game_ci] retention_days must be 1–90 (GitHub's artifact limit)");
        }
        Ok(())
    }
}

/// What the generator reads from the project itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFacts {
    pub editor_version: Option<String>,
    /// Revision hash from `m_EditorVersionWithRevision` (shown; `unityVersion: auto` reads the file).
    pub changeset: Option<String>,
    pub lfs: bool,
    /// Standalone scripting backend is IL2CPP.
    pub il2cpp: bool,
    pub product_name: Option<String>,
    /// Test assemblies (asmdefs referencing the test framework) exist.
    pub has_tests: bool,
}

pub fn parse_project_version(text: &str) -> (Option<String>, Option<String>) {
    let mut version = None;
    let mut changeset = None;
    for line in text.lines() {
        if let Some(v) = line.trim().strip_prefix("m_EditorVersion:") {
            version = Some(v.trim().to_owned()).filter(|v| !v.is_empty());
        } else if let Some(v) = line.trim().strip_prefix("m_EditorVersionWithRevision:") {
            if let (Some(a), Some(b)) = (v.find('('), v.find(')')) {
                changeset = Some(v[a + 1..b].trim().to_owned()).filter(|c| c.chars().all(|c| c.is_ascii_hexdigit()) && !c.is_empty());
            }
        }
    }
    (version, changeset)
}

/// `scriptingBackend:` → `Standalone: 1` means IL2CPP (0 = Mono) in ProjectSettings.asset.
pub fn parse_il2cpp(project_settings: &str) -> bool {
    let mut in_block = false;
    for line in project_settings.lines() {
        let t = line.trim();
        if t == "scriptingBackend:" {
            in_block = true;
            continue;
        }
        if in_block {
            if !line.starts_with("    ") {
                in_block = false;
                continue;
            }
            if let Some(v) = t.strip_prefix("Standalone:") {
                return v.trim() == "1";
            }
        }
    }
    false
}

pub fn parse_product_name(project_settings: &str) -> Option<String> {
    project_settings.lines().find_map(|l| l.trim().strip_prefix("productName:")).map(|v| v.trim().trim_matches('\'').trim_matches('"').to_owned()).filter(|v| !v.is_empty())
}

pub fn detect(root: &Path, project_path: &str) -> ProjectFacts {
    let proj = if project_path.is_empty() { root.to_path_buf() } else { root.join(project_path) };
    let pv = std::fs::read_to_string(proj.join("ProjectSettings/ProjectVersion.txt")).unwrap_or_default();
    let (editor_version, changeset) = parse_project_version(&pv);
    let ps = std::fs::read_to_string(proj.join("ProjectSettings/ProjectSettings.asset")).unwrap_or_default();
    let attrs = std::fs::read_to_string(root.join(".gitattributes")).unwrap_or_default();
    let has_tests = walk_asmdefs(&proj.join("Assets")).into_iter().any(|t| t.contains("UNITY_INCLUDE_TESTS") || t.contains("nunit.framework.dll") || t.contains("UnityEngine.TestRunner"));
    ProjectFacts { editor_version, changeset, lfs: attrs.lines().any(|l| l.contains("filter=lfs")), il2cpp: parse_il2cpp(&ps), product_name: parse_product_name(&ps), has_tests }
}

fn walk_asmdefs(dir: &Path) -> Vec<String> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if out.len() < 500 {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "asmdef") {
                out.push(std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    out
}

/// Pinned butler for the itch.io job (the app passes toolchain-manager's pin).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButlerPin {
    pub version: String,
    /// SHA-256 of `butler-linux-amd64.zip`.
    pub sha256: String,
}

/// A GitHub secret the workflows read (names only — values never pass through the studio).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretReq {
    pub name: &'static str,
    pub why: String,
    pub how: String,
    /// A file's contents (e.g. the .ulf license) rather than a typed value.
    pub from_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Generated {
    pub files: Vec<GeneratedFile>,
    pub secrets: Vec<SecretReq>,
    pub warnings: Vec<String>,
    pub targets: Vec<BuildTarget>,
}

pub struct GenInput<'a> {
    pub settings: &'a GameCiSettings,
    pub facts: &'a ProjectFacts,
    pub itch: &'a ItchSettings,
    pub android_app_bundle: bool,
    pub butler: Option<ButlerPin>,
}

/// GameCI `targetPlatform` names.
pub fn platform_name(t: BuildTarget) -> &'static str {
    match t {
        BuildTarget::Windows64 => "StandaloneWindows64",
        BuildTarget::Macos => "StandaloneOSX",
        BuildTarget::Linux64 => "StandaloneLinux64",
        BuildTarget::Android => "Android",
        BuildTarget::Ios => "iOS",
        BuildTarget::Webgl => "WebGL",
    }
}

/// Runner per target. Mono builds cross-compile in GameCI's Linux images; IL2CPP needs the
/// target's own OS for desktop players (GameCI "Advanced IL2CPP example").
pub fn runner(t: BuildTarget, il2cpp: bool) -> &'static str {
    match t {
        BuildTarget::Windows64 if il2cpp => "windows-2022",
        BuildTarget::Macos if il2cpp => "macos-latest",
        _ => "ubuntu-latest",
    }
}

pub fn license_secret_names(k: LicenseKind) -> &'static [&'static str] {
    match k {
        LicenseKind::Personal => &["UNITY_LICENSE", "UNITY_EMAIL", "UNITY_PASSWORD"],
        LicenseKind::Pro => &["UNITY_SERIAL", "UNITY_EMAIL", "UNITY_PASSWORD"],
        LicenseKind::Server => &[],
    }
}

pub const ANDROID_SECRETS: [&str; 4] = ["ANDROID_KEYSTORE_BASE64", "ANDROID_KEYSTORE_PASS", "ANDROID_KEYALIAS_NAME", "ANDROID_KEYALIAS_PASS"];
pub const ULF_PATHS: [(&str, &str); 3] = [
    ("Windows", r"C:\ProgramData\Unity\Unity_lic.ulf"),
    ("macOS", "/Library/Application Support/Unity/Unity_lic.ulf"),
    ("Linux", "~/.local/share/unity3d/Unity/Unity_lic.ulf"),
];

fn secret_env(k: LicenseKind) -> Y {
    Y::Map(license_secret_names(k).iter().map(|n| (n.to_string(), s(format!("${{{{ secrets.{n} }}}}")))).collect())
}

fn sanitize_build_name(n: &str) -> String {
    let cleaned: String = n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else if c == ' ' { '_' } else { '-' }).collect();
    let cleaned = cleaned.trim_matches(|c| c == '-' || c == '_').to_owned();
    if cleaned.is_empty() { "Game".into() } else { cleaned }
}

/// `if:` guard: skip Unity jobs for pull requests from forks (they get no secrets).
pub const FORK_GUARD: &str = "${{ github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository }}";

struct Ctx<'a> {
    st: &'a GameCiSettings,
    lfs: bool,
    il2cpp: bool,
    targets: Vec<BuildTarget>,
    build_name: String,
    android_bundle: bool,
}

impl Ctx<'_> {
    fn p(&self, rel: &str) -> String {
        if self.st.project_path.is_empty() { rel.to_owned() } else { format!("{}/{rel}", self.st.project_path) }
    }

    fn hash_expr(&self) -> String {
        format!("${{{{ hashFiles('{}', '{}', '{}') }}}}", self.p("Assets/**"), self.p("Packages/**"), self.p("ProjectSettings/**"))
    }

    fn checkout(&self, full_history: bool) -> Y {
        let mut with = vec![];
        if full_history {
            with.push(("fetch-depth", Y::Int(0))); // unity-builder's Semantic versioning reads tags
        }
        // `git lfs pull` (below) reuses the checkout credentials; without LFS keep them out of the job
        if !self.lfs {
            with.push(("persist-credentials", Y::Bool(false)));
        }
        map(vec![("name", s("Checkout")), ("uses", CHECKOUT.uses()), ("with", map(with))])
    }

    /// GameCI "Simple example with Git LFS": cache `.git/lfs` by the LFS object list, then pull.
    fn lfs_steps(&self) -> Vec<Y> {
        if !self.lfs {
            return vec![];
        }
        vec![
            map(vec![("name", s("List LFS objects")), ("shell", s("bash")), ("run", s("git lfs ls-files -l | cut -d' ' -f1 | sort > .lfs-assets-id"))]),
            map(vec![
                ("name", s("Restore LFS cache")),
                ("uses", CACHE.uses()),
                ("with", map(vec![("path", s(".git/lfs")), ("key", s("${{ runner.os }}-lfs-${{ hashFiles('.lfs-assets-id') }}"))])),
            ]),
            map(vec![("name", s("Git LFS pull")), ("shell", s("bash")), ("run", Y::Block("git lfs pull\ngit add .\ngit reset --hard\n".into()))]),
        ]
    }

    fn library_cache(&self, prefix: &str) -> Y {
        let lib = self.p("Library");
        map(vec![
            ("name", s("Cache Library")),
            ("uses", CACHE.uses()),
            ("with", map(vec![("path", s(lib)), ("key", s(format!("Library-{prefix}-{}", self.hash_expr()))), ("restore-keys", Y::Block(format!("Library-{prefix}-\nLibrary-\n")))])),
        ])
    }

    fn unity_with(&self, mut extra: Vec<(&'static str, Y)>) -> Y {
        let mut w: Vec<(&str, Y)> = vec![];
        if !self.st.project_path.is_empty() {
            w.push(("projectPath", s(self.st.project_path.clone())));
        }
        if self.st.license == LicenseKind::Server {
            w.push(("unityLicensingServer", s(self.st.license_server.trim())));
        }
        w.append(&mut extra);
        map(w)
    }

    fn unity_step(&self, name: &str, id: Option<&str>, pin: ActionPin, with: Y, cond: Option<&str>) -> Y {
        let mut m: Vec<(&str, Y)> = vec![("name", s(name))];
        if let Some(c) = cond {
            m.push(("if", s(c)));
        }
        if let Some(id) = id {
            m.push(("id", s(id)));
        }
        m.push(("uses", pin.uses()));
        if self.st.license != LicenseKind::Server {
            m.push(("env", secret_env(self.st.license)));
        }
        m.push(("with", with));
        map(m)
    }

    fn test_job(&self) -> Y {
        let mut with = vec![("testMode", s(self.st.test_mode.input())), ("artifactsPath", s("test-results"))];
        if self.st.checks {
            with.push(("githubToken", s("${{ secrets.GITHUB_TOKEN }}")));
            with.push(("checkName", s("Unity tests")));
        }
        let mut steps = vec![self.checkout(false)];
        steps.extend(self.lfs_steps());
        steps.push(self.library_cache("test"));
        steps.push(self.unity_step("Run EditMode + PlayMode tests", Some("tests"), UNITY_TEST_RUNNER, self.unity_with(with), None));
        steps.push(map(vec![
            ("name", s("Upload test results")),
            ("if", s("always()")),
            ("uses", UPLOAD_ARTIFACT.uses()),
            ("with", map(vec![("name", s("Test results")), ("path", s("${{ steps.tests.outputs.artifactsPath }}")), ("retention-days", Y::Int(self.st.retention_days as i64))])),
        ]));
        let mut job: Vec<(&str, Y)> = vec![("name", s("Tests (EditMode + PlayMode)")), ("if", s(FORK_GUARD)), ("runs-on", s("ubuntu-latest")), ("timeout-minutes", Y::Int(90))];
        if self.st.checks {
            job.push(("permissions", map(vec![("contents", s("read")), ("checks", s("write"))])));
        }
        job.push(("steps", seq(steps)));
        map(job)
    }

    fn build_job(&self, needs_test: bool, guard: bool) -> Y {
        let include: Vec<Y> = self
            .targets
            .iter()
            .map(|t| map(vec![("targetPlatform", s(platform_name(*t))), ("os", s(runner(*t, self.il2cpp)))]))
            .collect();
        let has_android = self.targets.contains(&BuildTarget::Android);
        let mut steps = vec![];
        if has_android {
            // GameCI: Android builds need the extra disk on hosted Linux runners
            steps.push(map(vec![
                ("name", s("Free disk space (Android)")),
                ("if", s("matrix.targetPlatform == 'Android'")),
                ("uses", FREE_DISK_SPACE.uses()),
                ("with", map(vec![("tool-cache", Y::Bool(false))])),
            ]));
        }
        steps.push(self.checkout(true));
        steps.extend(self.lfs_steps());
        steps.push(self.library_cache("${{ matrix.targetPlatform }}"));
        let common = |extra: Vec<(&'static str, Y)>| {
            let mut w = vec![("targetPlatform", s("${{ matrix.targetPlatform }}")), ("buildName", s(self.build_name.clone()))];
            w.extend(extra);
            self.unity_with(w)
        };
        if has_android {
            steps.push(self.unity_step("Build", None, UNITY_BUILDER, common(vec![]), Some("matrix.targetPlatform != 'Android'")));
            let mut android = vec![("androidExportType", s(if self.android_bundle { "androidAppBundle" } else { "androidPackage" }))];
            if self.st.android_signing {
                android.extend([
                    ("androidKeystoreName", s("user.keystore")),
                    ("androidKeystoreBase64", s("${{ secrets.ANDROID_KEYSTORE_BASE64 }}")),
                    ("androidKeystorePass", s("${{ secrets.ANDROID_KEYSTORE_PASS }}")),
                    ("androidKeyaliasName", s("${{ secrets.ANDROID_KEYALIAS_NAME }}")),
                    ("androidKeyaliasPass", s("${{ secrets.ANDROID_KEYALIAS_PASS }}")),
                ]);
            }
            steps.push(self.unity_step("Build (Android)", None, UNITY_BUILDER, common(android), Some("matrix.targetPlatform == 'Android'")));
        } else {
            steps.push(self.unity_step("Build", None, UNITY_BUILDER, common(vec![]), None));
        }
        steps.push(map(vec![
            ("name", s("Upload build")),
            ("uses", UPLOAD_ARTIFACT.uses()),
            ("with", map(vec![("name", s("Build-${{ matrix.targetPlatform }}")), ("path", s(self.p("build/${{ matrix.targetPlatform }}"))), ("retention-days", Y::Int(self.st.retention_days as i64))])),
        ]));
        let mut job: Vec<(&str, Y)> = vec![("name", s("Build ${{ matrix.targetPlatform }}"))];
        if needs_test {
            job.push(("needs", s("test")));
        }
        if guard {
            job.push(("if", s(FORK_GUARD)));
        }
        job.push(("runs-on", s("${{ matrix.os }}")));
        job.push(("timeout-minutes", Y::Int(150)));
        job.push(("strategy", map(vec![("fail-fast", Y::Bool(false)), ("matrix", map(vec![("include", seq(include))]))])));
        job.push(("steps", seq(steps)));
        map(job)
    }
}

fn header(title: &str, facts: &ProjectFacts) -> Vec<String> {
    let mut h = vec![
        format!("{title} — generated by MAGS (Game CI panel). Regenerate there; hand edits are overwritten."),
        "GameCI docs: https://game.ci/docs/github/getting-started".to_owned(),
        String::new(),
        "Secrets: set them in GitHub → Settings → Secrets and variables → Actions (or `gh secret set NAME`).".to_owned(),
        "Pull requests from forks get no secrets from GitHub, so Unity jobs are skipped for them.".to_owned(),
        "Third-party actions are pinned to full commit SHAs (tag in the trailing comment).".to_owned(),
    ];
    if let Some(v) = &facts.editor_version {
        h.push(format!(
            "Unity {v}{} — unityVersion defaults to `auto` (read from ProjectSettings/ProjectVersion.txt on every run).",
            facts.changeset.as_deref().map(|c| format!(" ({c})")).unwrap_or_default()
        ));
    }
    h
}

fn branch_seq(branches: &[String]) -> Y {
    seq(branches.iter().map(|b| s(b.clone())).collect())
}

/// Build the workflow files for these settings.
pub fn generate(input: &GenInput) -> Result<Generated> {
    let st = input.settings;
    st.validate()?;
    let targets = st.build_targets();
    if targets.is_empty() {
        bail!("pick at least one build target for CI");
    }
    let facts = input.facts;
    let lfs = st.lfs.unwrap_or(facts.lfs);
    let il2cpp = st.il2cpp.unwrap_or(facts.il2cpp);
    let ctx = Ctx {
        st,
        lfs,
        il2cpp,
        targets: targets.clone(),
        build_name: sanitize_build_name(facts.product_name.as_deref().unwrap_or("Game")),
        android_bundle: input.android_app_bundle,
    };
    let mut warnings = vec![];
    if targets.contains(&BuildTarget::Ios) {
        warnings.push("iOS: CI exports the Xcode project only; signing and the .ipa need a Mac with your Apple team (Ship tab → Devices).".into());
    }
    if il2cpp && targets.iter().any(|t| matches!(t, BuildTarget::Windows64 | BuildTarget::Macos)) {
        warnings.push("IL2CPP desktop builds run on Windows/macOS runners, which use 2× / 10× the GitHub Actions minutes of Linux.".into());
    }
    if st.tests && !facts.has_tests {
        warnings.push("No test assemblies found (asmdefs with UNITY_INCLUDE_TESTS): the test job will pass with 0 tests until QA adds some.".into());
    }
    if lfs {
        warnings.push("Git LFS: objects are cached between runs, but LFS bandwidth still counts against your GitHub quota.".into());
    }
    if targets.contains(&BuildTarget::Android) && input.android_app_bundle && !st.android_signing {
        warnings.push("Android App Bundles must be signed with your upload key for Google Play — enable Android signing and add the ANDROID_KEYSTORE_* secrets.".into());
    }
    let itch_targets: Vec<BuildTarget> = targets.iter().copied().filter(|t| t.publishable()).collect();
    if st.itch && !input.itch.configured() {
        bail!("itch.io deploy needs [publish.itch] user and game (Ship tab → Publish) first");
    }
    if st.itch && itch_targets.is_empty() {
        bail!("none of the CI targets can be published to itch.io");
    }
    if st.itch && input.butler.is_none() {
        bail!("itch.io deploy needs the pinned butler version (internal: no ButlerPin)");
    }

    // ---------------------------------------------------------------- game-ci.yml
    let path_ignore = seq(vec![s("**/*.md"), s("Docs/**")]);
    let mut push = vec![("branches", branch_seq(&st.branches))];
    push.push(("paths-ignore", path_ignore.clone()));
    let on = map(vec![("push", map(push)), ("pull_request", map(vec![("paths-ignore", path_ignore)])), ("workflow_dispatch", map(vec![]))]);
    let mut jobs: Vec<(&str, Y)> = vec![];
    if st.tests {
        jobs.push(("test", ctx.test_job()));
    }
    jobs.push(("build", ctx.build_job(st.tests, true)));
    let doc = map(vec![
        ("name", s("Game CI")),
        ("on", on),
        ("permissions", map(vec![("contents", s("read"))])),
        ("concurrency", map(vec![("group", s("game-ci-${{ github.ref }}")), ("cancel-in-progress", Y::Bool(true))])),
        ("jobs", map(jobs)),
    ]);
    let mut files = vec![GeneratedFile { path: WORKFLOW_PATH.into(), content: yaml::emit(&header("Game CI: tests + builds", facts), &doc) }];

    // ---------------------------------------------------------------- game-release.yml
    if st.release || st.itch {
        let mut rjobs: Vec<(&str, Y)> = vec![("build", ctx.build_job(false, false))];
        if st.release {
            rjobs.push((
                "github-release",
                map(vec![
                    ("name", s("GitHub Release")),
                    ("needs", s("build")),
                    ("runs-on", s("ubuntu-latest")),
                    ("permissions", map(vec![("contents", s("write"))])),
                    (
                        "steps",
                        seq(vec![
                            map(vec![("name", s("Download builds")), ("uses", DOWNLOAD_ARTIFACT.uses()), ("with", map(vec![("pattern", s("Build-*")), ("path", s("artifacts"))]))]),
                            map(vec![
                                ("name", s("Create release with zipped builds")),
                                ("env", map(vec![("GH_TOKEN", s("${{ github.token }}"))])),
                                (
                                    "run",
                                    Y::Block(format!(
                                        "set -euo pipefail\ncd artifacts\nfor d in */; do\n  t=\"${{d%/}}\"\n  t=\"${{t#Build-}}\"\n  (cd \"$d\" && zip -qr \"../{}-$t.zip\" .)\ndone\ngh release create \"$GITHUB_REF_NAME\" --repo \"$GITHUB_REPOSITORY\" --verify-tag --generate-notes ./*.zip\n",
                                        ctx.build_name
                                    )),
                                ),
                            ]),
                        ]),
                    ),
                ]),
            ));
        }
        if st.itch {
            let pin = input.butler.as_ref().unwrap();
            let it = input.itch;
            let mut push_lines = String::from("set -euo pipefail\nVERSION=\"${GITHUB_REF_NAME#v}\"\n");
            for t in &itch_targets {
                push_lines.push_str(&format!("\"$BUTLER\" push \"artifacts/Build-{}\" \"{}/{}:{}\" --userversion \"$VERSION\"\n", platform_name(*t), it.user.trim(), it.game.trim(), it.channel(*t)));
            }
            rjobs.push((
                "itch",
                map(vec![
                    ("name", s("itch.io (butler)")),
                    ("needs", s("build")),
                    ("runs-on", s("ubuntu-latest")),
                    // add required reviewers to the `itch` environment to approve every upload
                    ("environment", s("itch")),
                    (
                        "steps",
                        seq(vec![
                            map(vec![("name", s("Download builds")), ("uses", DOWNLOAD_ARTIFACT.uses()), ("with", map(vec![("pattern", s("Build-*")), ("path", s("artifacts"))]))]),
                            map(vec![
                                ("name", s(format!("Install butler {} (SHA-256 pinned)", pin.version))),
                                (
                                    "run",
                                    Y::Block(format!(
                                        "set -euo pipefail\ncurl -fsSL -o butler.zip \"https://github.com/itchio/butler/releases/download/v{v}/butler-linux-amd64.zip\"\necho \"{sha}  butler.zip\" | sha256sum -c -\nunzip -q butler.zip -d butler-bin\nBUTLER=\"$(find \"$PWD/butler-bin\" -type f -name butler | head -n 1)\"\nchmod +x \"$BUTLER\"\necho \"BUTLER=$BUTLER\" >> \"$GITHUB_ENV\"\n",
                                        v = pin.version,
                                        sha = pin.sha256
                                    )),
                                ),
                            ]),
                            map(vec![("name", s("Push to itch.io")), ("env", map(vec![("BUTLER_API_KEY", s("${{ secrets.BUTLER_API_KEY }}"))])), ("run", Y::Block(push_lines))]),
                        ]),
                    ),
                ]),
            ));
        }
        let rdoc = map(vec![
            ("name", s("Game release")),
            ("on", map(vec![("push", map(vec![("tags", seq(vec![s("v*")]))]))])),
            ("permissions", map(vec![("contents", s("read"))])),
            ("concurrency", map(vec![("group", s("game-release-${{ github.ref }}")), ("cancel-in-progress", Y::Bool(false))])),
            ("jobs", Y::Map(rjobs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())),
        ]);
        let mut h = header("Game release: tag vX.Y.Z → builds, GitHub Release, itch.io", facts);
        h.push("Steam: upload from the studio's Ship tab (steamcmd needs your interactive Steam Guard login; not automated here).".into());
        files.push(GeneratedFile { path: RELEASE_PATH.into(), content: yaml::emit(&h, &rdoc) });
    }

    Ok(Generated { files, secrets: secrets_for(st, &targets), warnings, targets })
}

/// The secrets the generated workflows read, with where to get each value.
pub fn secrets_for(st: &GameCiSettings, targets: &[BuildTarget]) -> Vec<SecretReq> {
    let mut v = vec![];
    match st.license {
        LicenseKind::Personal => v.push(SecretReq {
            name: "UNITY_LICENSE",
            why: "Activates your free Personal license in CI".into(),
            how: format!(
                "Unity Hub → Preferences → Licenses → Add → Get a free personal license, then paste the whole Unity_lic.ulf file ({}). Sign out of Unity Hub afterwards so your machine doesn't hold the seat.",
                ULF_PATHS.iter().map(|(os, p)| format!("{os}: {p}")).collect::<Vec<_>>().join("; ")
            ),
            from_file: true,
        }),
        LicenseKind::Pro => v.push(SecretReq {
            name: "UNITY_SERIAL",
            why: "Activates your Plus/Pro seat in CI".into(),
            how: "The serial key (XX-XXXX-XXXX-XXXX-XXXX-XXXX) from id.unity.com → Subscriptions. Return the license in Unity Hub first so CI doesn't use a second seat.".into(),
            from_file: false,
        }),
        LicenseKind::Server => {}
    }
    if st.license != LicenseKind::Server {
        v.push(SecretReq { name: "UNITY_EMAIL", why: "Your Unity account e-mail (license activation)".into(), how: "The e-mail you sign in to Unity with.".into(), from_file: false });
        v.push(SecretReq { name: "UNITY_PASSWORD", why: "Your Unity account password (license activation)".into(), how: "Typed into gh's prompt — the studio never sees it.".into(), from_file: false });
    }
    if st.itch {
        v.push(SecretReq { name: "BUTLER_API_KEY", why: "itch.io uploads from the release workflow".into(), how: "itch.io → Settings → API keys → Generate new API key.".into(), from_file: false });
    }
    if st.android_signing && targets.contains(&BuildTarget::Android) {
        v.push(SecretReq { name: "ANDROID_KEYSTORE_BASE64", why: "Android signing keystore".into(), how: "base64 of your .keystore file (e.g. `base64 -w0 user.keystore`) — paste the output.".into(), from_file: true });
        v.push(SecretReq { name: "ANDROID_KEYSTORE_PASS", why: "Keystore password".into(), how: "Typed into gh's prompt.".into(), from_file: false });
        v.push(SecretReq { name: "ANDROID_KEYALIAS_NAME", why: "Key alias in the keystore".into(), how: "The alias name (not secret, but kept with the others).".into(), from_file: false });
        v.push(SecretReq { name: "ANDROID_KEYALIAS_PASS", why: "Key alias password".into(), how: "Typed into gh's prompt.".into(), from_file: false });
    }
    v
}

/// The local files and revision displayed with the generated workflow proposal.
#[derive(Clone, PartialEq, Eq)]
pub struct WorkflowReview {
    pub generated: Generated,
    pub current: Vec<Option<String>>,
    pub revision: Option<(String, String)>,
}

impl WorkflowReview {
    pub fn read(root: &Path, generated: Generated) -> Result<Self> {
        use std::io::Read;

        let revision = git2::Repository::open(root).ok().and_then(|repo| {
            let head = repo.head().ok()?;
            Some((head.name().ok()?.strip_prefix("refs/heads/")?.to_owned(), head.target()?.to_string()))
        });
        let mut current = Vec::with_capacity(generated.files.len());
        for file in &generated.files {
            let path = reviewed_workflow_path(root, &file.path)?;
            let text = match std::fs::File::open(&path) {
                Ok(source) => {
                    let mut text = String::new();
                    const MAX_WORKFLOW_BYTES: u64 = 1_048_576;
                    source.take(MAX_WORKFLOW_BYTES + 1).read_to_string(&mut text)?;
                    anyhow::ensure!(text.len() as u64 <= MAX_WORKFLOW_BYTES, "Workflow is too large to review: {}", file.path);
                    Some(text)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            current.push(text);
        }
        Ok(Self { generated, current, revision })
    }

    pub fn changed_paths(&self) -> Vec<String> {
        self.generated.files.iter().zip(&self.current)
            .filter(|(file, old)| old.as_deref() != Some(file.content.as_str()))
            .map(|(file, _)| file.path.clone()).collect()
    }

    pub fn verify(&self, root: &Path) -> Result<()> {
        anyhow::ensure!(self.revision.is_some(), "Open a Git branch with an initial commit to apply this workflow.");
        let current = Self::read(root, self.generated.clone())?;
        anyhow::ensure!(
            current == *self,
            "The branch, revision or workflow files changed after preview. Update the preview before committing."
        );
        Ok(())
    }
}

fn reviewed_workflow_path(root: &Path, relative: &str) -> Result<PathBuf> {
    anyhow::ensure!(matches!(relative, WORKFLOW_PATH | RELEASE_PATH), "Unknown generated workflow path");
    let (absolute, _) = crate::guard::resolve_in_root(root, relative)?;
    // Reject links in the destination as well as links escaping the project.
    for name in [".github", ".github/workflows", relative] {
        let path = crate::guard::dunce_canonical(root).join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => anyhow::ensure!(
                crate::guard::dunce_canonical(&path) == path
                    && (if name == relative { meta.is_file() } else { meta.is_dir() }),
                "Workflow destination is not a regular path: {name}"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(absolute)
}

/// Write the generated files under the project root (only paths inside `.github/workflows/`).
pub fn write(root: &Path, g: &Generated) -> Result<Vec<PathBuf>> {
    let mut out = vec![];
    for f in &g.files {
        if !f.path.starts_with(".github/workflows/") || f.path.contains("..") {
            bail!("refusing to write `{}` outside .github/workflows/", f.path);
        }
        let p = root.join(&f.path);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, &f.content).with_context(|| format!("writing {}", p.display()))?;
        out.push(p);
    }
    Ok(out)
}

/// Generated files whose on-disk content differs (or is missing).
pub fn changed_files(root: &Path, g: &Generated) -> Vec<String> {
    g.files.iter().filter(|f| std::fs::read_to_string(root.join(&f.path)).ok().as_deref() != Some(f.content.as_str())).map(|f| f.path.clone()).collect()
}

// ---------------------------------------------------------------------- gh (read-only + secret set)

fn check_repo(repo: &str) -> Result<()> {
    let ok = |p: &str| !p.is_empty() && p != "." && p != ".." && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !repo.split_once('/').is_some_and(|(o, n)| ok(o) && ok(n)) {
        bail!("GitHub repo must look like owner/name (got `{repo}`)");
    }
    Ok(())
}

fn check_secret_name(name: &str) -> Result<()> {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_uppercase() || c == '_');
    if !first_ok || !name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') || name.starts_with("GITHUB_") {
        bail!("`{name}` is not a valid GitHub Actions secret name");
    }
    Ok(())
}

/// `gh secret list` (names and dates only — GitHub never returns values).
pub fn secret_list_args(repo: &str) -> Result<Vec<String>> {
    check_repo(repo)?;
    Ok(["secret", "list", "--repo", repo, "--json", "name,updatedAt"].map(String::from).to_vec())
}

pub fn parse_secret_names(json: &str) -> Result<BTreeSet<String>> {
    #[derive(Deserialize)]
    struct S {
        name: String,
    }
    let v: Vec<S> = serde_json::from_str(json.trim()).context("parsing `gh secret list --json name`")?;
    Ok(v.into_iter().map(|s| s.name).collect())
}

/// The interactive command the user runs (in a terminal we open): gh prompts for the value.
pub fn secret_set_command(repo: &str, name: &str) -> Result<Vec<String>> {
    check_repo(repo)?;
    check_secret_name(name)?;
    Ok(["gh", "secret", "set", name, "--repo", repo].map(String::from).to_vec())
}

/// Shell line that sets a secret from a file (shown to copy; e.g. the .ulf license).
pub fn secret_from_file_hint(repo: &str, name: &str, os: HostOs) -> Result<String> {
    check_repo(repo)?;
    check_secret_name(name)?;
    Ok(match os {
        HostOs::Windows => format!("Get-Content -Raw \"{}\" | gh secret set {name} --repo {repo}", ULF_PATHS[0].1),
        HostOs::MacOS => format!("gh secret set {name} --repo {repo} < \"{}\"", ULF_PATHS[1].1),
        HostOs::Linux => format!("gh secret set {name} --repo {repo} < {}", ULF_PATHS[2].1),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    MacOS,
    Linux,
}

impl HostOs {
    pub fn current() -> Self {
        if cfg!(windows) {
            HostOs::Windows
        } else if cfg!(target_os = "macos") {
            HostOs::MacOS
        } else {
            HostOs::Linux
        }
    }
}

/// Program + args that open a new terminal window running `cmd` (validated words only: the
/// command is built from [`secret_set_command`], so no shell metacharacters reach the terminal).
pub fn terminal_launch(os: HostOs, cmd: &[String]) -> Result<(String, Vec<String>)> {
    for w in cmd {
        if w.is_empty() || !w.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) {
            bail!("refusing to open a terminal for `{w}`");
        }
    }
    let line = cmd.join(" ");
    Ok(match os {
        // `start` opens a new console; `/k` keeps it open so the user sees gh's result
        HostOs::Windows => ("cmd.exe".into(), vec!["/c".into(), "start".into(), "GitHub secret".into(), "cmd.exe".into(), "/k".into(), line]),
        HostOs::MacOS => (
            "/usr/bin/osascript".into(),
            vec!["-e".into(), format!("tell application \"Terminal\" to do script \"{line}\""), "-e".into(), "tell application \"Terminal\" to activate".into()],
        ),
        HostOs::Linux => ("x-terminal-emulator".into(), vec!["-e".into(), "sh".into(), "-c".into(), format!("{line}; echo; echo 'Press Enter to close'; read _")]),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunInfo {
    #[serde(rename = "databaseId")]
    pub id: u64,
    #[serde(default)]
    pub display_title: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: String,
    #[serde(default)]
    pub head_branch: String,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub workflow_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobInfo {
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: String,
    #[serde(default)]
    pub url: String,
}

pub fn run_list_args(repo: &str, workflow_file: &str) -> Result<Vec<String>> {
    check_repo(repo)?;
    if !workflow_file.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        bail!("bad workflow file name `{workflow_file}`");
    }
    Ok(["run", "list", "--repo", repo, "--workflow", workflow_file, "--limit", "5", "--json", "databaseId,displayTitle,status,conclusion,headBranch,event,createdAt,url,workflowName"].map(String::from).to_vec())
}

pub fn run_jobs_args(repo: &str, id: u64) -> Result<Vec<String>> {
    check_repo(repo)?;
    Ok(vec!["run".into(), "view".into(), id.to_string(), "--repo".into(), repo.into(), "--json".into(), "jobs".into()])
}

pub fn parse_runs(json: &str) -> Result<Vec<RunInfo>> {
    serde_json::from_str(json.trim()).context("parsing `gh run list --json`")
}

pub fn parse_jobs(json: &str) -> Result<Vec<JobInfo>> {
    #[derive(Deserialize)]
    struct J {
        jobs: Vec<JobInfo>,
    }
    Ok(serde_json::from_str::<J>(json.trim()).context("parsing `gh run view --json jobs`")?.jobs)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Badge {
    Passed,
    Failed,
    Running,
    Queued,
    Cancelled,
    Skipped,
    Unknown,
}

impl Badge {
    pub fn of(status: &str, conclusion: &str) -> Self {
        match (status, conclusion) {
            ("completed", "success") => Badge::Passed,
            ("completed", "failure" | "timed_out" | "startup_failure" | "action_required") => Badge::Failed,
            ("completed", "cancelled") => Badge::Cancelled,
            ("completed", "skipped" | "neutral") => Badge::Skipped,
            ("in_progress", _) => Badge::Running,
            ("queued" | "waiting" | "pending" | "requested", _) => Badge::Queued,
            _ => Badge::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Badge::Passed => "passed",
            Badge::Failed => "failed",
            Badge::Running => "running",
            Badge::Queued => "queued",
            Badge::Cancelled => "cancelled",
            Badge::Skipped => "skipped",
            Badge::Unknown => "unknown",
        }
    }
}

#[cfg(test)]
mod tests;
