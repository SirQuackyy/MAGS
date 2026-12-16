//! Measured line coverage from Unity's Code Coverage package (`com.unity.testtools.codecoverage`):
//! parse its OpenCover XML (`<CoverageSession><Modules><Module><Files/><Classes>…<SequencePoint
//! vc sl …/>`), merge EditMode + PlayMode results, and build the batch-mode command that produces
//! them (flags per the package manual "Using Code Coverage in batchmode": `-runTests
//! -testPlatform <p> -debugCodeOptimization -enableCodeCoverage -coverageResultsPath <dir>
//! -coverageOptions "…;assemblyFilters:…;pathFilters:…"`).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const PACKAGE: &str = "com.unity.testtools.codecoverage";

/// Line coverage of one source file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLines {
    pub covered: usize,
    pub total: usize,
}

impl FileLines {
    pub fn pct(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.covered as f64 * 100.0 / self.total as f64
        }
    }
}

/// Merged measured coverage.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Measured {
    /// Result files that were merged.
    pub sources: Vec<String>,
    /// Newest result file time (ms since epoch).
    pub generated_ms: i64,
    pub lines_covered: usize,
    pub lines_total: usize,
    /// Project-relative path (`Assets/…`) → lines.
    pub files: BTreeMap<String, FileLines>,
    /// `Namespace.Class` → (visited methods, methods).
    pub classes: BTreeMap<String, (usize, usize)>,
}

impl Measured {
    pub fn pct(&self) -> f64 {
        if self.lines_total == 0 {
            0.0
        } else {
            self.lines_covered as f64 * 100.0 / self.lines_total as f64
        }
    }
}

/// `C:/Proj/Assets/X.cs` / `/home/me/proj/Assets/X.cs` → `Assets/X.cs` (or the path unchanged).
pub fn project_relative(full: &str) -> String {
    let p = full.replace('\\', "/");
    match p.find("/Assets/") {
        Some(i) => p[i + 1..].to_owned(),
        None if p.starts_with("Assets/") => p,
        None => p,
    }
}

/// Accumulates line hits across result files.
#[derive(Default)]
struct Acc {
    lines: BTreeMap<String, BTreeMap<u32, bool>>,
    classes: BTreeMap<String, (usize, usize)>,
}

fn add_xml(acc: &mut Acc, xml: &str) -> Result<()> {
    let doc = roxmltree::Document::parse(xml).context("not valid XML")?;
    let session = doc.root_element();
    anyhow::ensure!(session.has_tag_name("CoverageSession"), "not an OpenCover file (root is <{}>)", session.tag_name().name());
    for module in session.descendants().filter(|n| n.has_tag_name("Module")) {
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        for f in module.descendants().filter(|n| n.has_tag_name("File")) {
            if let (Some(uid), Some(path)) = (f.attribute("uid"), f.attribute("fullPath")) {
                files.insert(uid.to_owned(), project_relative(path));
            }
        }
        for class in module.descendants().filter(|n| n.has_tag_name("Class")) {
            let name = class.children().find(|c| c.has_tag_name("FullName")).and_then(|c| c.text()).unwrap_or("").trim().to_owned();
            let mut visited = 0;
            let mut methods = 0;
            for m in class.descendants().filter(|n| n.has_tag_name("Method")) {
                methods += 1;
                if m.attribute("visited") == Some("true") {
                    visited += 1;
                }
                let fref = m.children().find(|c| c.has_tag_name("FileRef")).and_then(|c| c.attribute("uid")).map(str::to_owned);
                for sp in m.descendants().filter(|n| n.has_tag_name("SequencePoint")) {
                    let uid = sp.attribute("fileid").map(str::to_owned).or_else(|| fref.clone());
                    let Some(path) = uid.and_then(|u| files.get(&u).cloned()) else { continue };
                    let Some(sl) = sp.attribute("sl").and_then(|v| v.parse::<u32>().ok()) else { continue };
                    let hit = sp.attribute("vc").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) > 0;
                    let e = acc.lines.entry(path).or_default().entry(sl).or_insert(false);
                    *e |= hit;
                }
            }
            if !name.is_empty() && methods > 0 {
                let e = acc.classes.entry(name).or_insert((0, 0));
                e.0 = e.0.max(visited);
                e.1 = e.1.max(methods);
            }
        }
    }
    Ok(())
}

/// Parse and merge OpenCover XML documents.
pub fn parse_many(docs: &[(String, String)]) -> Result<Measured> {
    let mut acc = Acc::default();
    let mut m = Measured::default();
    for (name, xml) in docs {
        add_xml(&mut acc, xml).with_context(|| name.clone())?;
        m.sources.push(name.clone());
    }
    for (path, lines) in acc.lines {
        let fl = FileLines { covered: lines.values().filter(|h| **h).count(), total: lines.len() };
        m.lines_covered += fl.covered;
        m.lines_total += fl.total;
        m.files.insert(path, fl);
    }
    m.classes = acc.classes;
    Ok(m)
}

fn ms(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// OpenCover result files of the newest run: the latest `.gamedev-studio/coverage/run-*`
/// folder the studio wrote, else the package's default `CodeCoverage/` folder.
pub fn result_files(root: &Path) -> Vec<PathBuf> {
    let studio = root.join(".gamedev-studio/coverage");
    let mut runs: Vec<PathBuf> = std::fs::read_dir(&studio).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("run-"))).collect()).unwrap_or_default();
    runs.sort();
    let dirs: Vec<PathBuf> = match runs.last() {
        Some(r) => vec![r.clone()],
        None => vec![root.join("CodeCoverage")],
    };
    let mut out = vec![];
    for d in dirs {
        for e in walkdir::WalkDir::new(&d).max_depth(5).into_iter().flatten() {
            let p = e.path();
            if e.file_type().is_file() && p.extension().and_then(|x| x.to_str()) == Some("xml") && std::fs::read_to_string(p).map(|s| s.contains("<CoverageSession")).unwrap_or(false) {
                out.push(p.to_path_buf());
            }
        }
    }
    out.sort();
    out
}

/// Load the newest measured coverage, if any.
pub fn load(root: &Path) -> Result<Option<Measured>> {
    let files = result_files(root);
    if files.is_empty() {
        return Ok(None);
    }
    let mut docs = vec![];
    let mut newest = 0;
    for f in &files {
        newest = newest.max(std::fs::metadata(f).and_then(|m| m.modified()).map(ms).unwrap_or(0));
        docs.push((f.strip_prefix(root).unwrap_or(f).to_string_lossy().replace('\\', "/"), std::fs::read_to_string(f)?));
    }
    let mut m = parse_many(&docs)?;
    m.generated_ms = newest;
    Ok(Some(m))
}

/// Is the Code Coverage package in `Packages/manifest.json`?
pub fn package_installed(root: &Path) -> bool {
    std::fs::read_to_string(root.join("Packages/manifest.json")).map(|s| s.contains(&format!("\"{PACKAGE}\""))).unwrap_or(false)
}

/// Test platform for a measured run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    EditMode,
    PlayMode,
}

impl Platform {
    pub fn arg(self) -> &'static str {
        match self {
            Platform::EditMode => "EditMode",
            Platform::PlayMode => "PlayMode",
        }
    }
}

/// Unity command-line arguments for one measured test run (Editor must not have the project open).
/// `assemblies` limits coverage to those assemblies (empty = the package default: everything
/// under Assets/); tests themselves are excluded by path.
pub fn measure_args(project: &Path, platform: Platform, results_dir: &Path, test_results: &Path, log: &Path, assemblies: &[String]) -> Vec<String> {
    let filters = if assemblies.is_empty() { "+<assets>".to_owned() } else { assemblies.iter().map(|a| format!("+{a}")).collect::<Vec<_>>().join(",") };
    vec![
        "-batchmode".into(),
        "-nographics".into(),
        "-projectPath".into(),
        project.display().to_string(),
        "-runTests".into(),
        "-testPlatform".into(),
        platform.arg().into(),
        "-testResults".into(),
        test_results.display().to_string(),
        "-debugCodeOptimization".into(),
        "-enableCodeCoverage".into(),
        "-coverageResultsPath".into(),
        results_dir.display().to_string(),
        "-coverageOptions".into(),
        format!("generateAdditionalMetrics;generateTestReferences;assemblyFilters:{filters};pathFilters:-**/Tests/**"),
        "-logFile".into(),
        log.display().to_string(),
    ]
}

/// Folder for a new measured run: `.gamedev-studio/coverage/run-<ms>`.
pub fn new_run_dir(root: &Path, now_ms: i64) -> PathBuf {
    root.join(".gamedev-studio/coverage").join(format!("run-{now_ms:013}"))
}

/// Distinct assemblies a coverage run should include (production assemblies, no tests).
pub fn production_assemblies(types: &[(super::discover::TypeInfo, String)]) -> Vec<String> {
    types.iter().map(|(_, a)| a.clone()).collect::<BTreeSet<_>>().into_iter().filter(|a| !a.contains("Test")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const SAMPLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<CoverageSession>
  <Summary numSequencePoints="5" visitedSequencePoints="3" sequenceCoverage="60" />
  <Modules>
    <Module hash="A1">
      <ModuleName>Game.Core</ModuleName>
      <Files>
        <File uid="1" fullPath="C:/Work/MyGame/Assets/_Project/Scripts/Core/Wallet.cs" />
        <File uid="2" fullPath="/home/me/MyGame/Assets/_Project/Scripts/Core/Timer.cs" />
      </Files>
      <Classes>
        <Class>
          <Summary numSequencePoints="4" visitedSequencePoints="3" />
          <FullName>Game.Core.Wallet</FullName>
          <Methods>
            <Method visited="true" cyclomaticComplexity="3" sequenceCoverage="100">
              <Name>System.Void Game.Core.Wallet::Add(System.Int32)</Name>
              <FileRef uid="1" />
              <SequencePoints>
                <SequencePoint vc="2" uspid="1" ordinal="0" sl="4" sc="5" el="4" ec="20" />
                <SequencePoint vc="1" uspid="2" ordinal="1" sl="5" sc="5" el="5" ec="20" />
              </SequencePoints>
            </Method>
            <Method visited="false" cyclomaticComplexity="1" sequenceCoverage="0">
              <Name>System.Boolean Game.Core.Wallet::Spend(System.Int32)</Name>
              <FileRef uid="1" />
              <SequencePoints>
                <SequencePoint vc="0" uspid="3" ordinal="0" sl="8" sc="5" el="8" ec="20" />
                <SequencePoint vc="0" uspid="4" ordinal="1" sl="9" sc="5" el="9" ec="20" fileid="1" />
              </SequencePoints>
            </Method>
          </Methods>
        </Class>
        <Class>
          <FullName>Game.Core.Timer</FullName>
          <Methods>
            <Method visited="true">
              <FileRef uid="2" />
              <SequencePoints><SequencePoint vc="5" sl="3" /></SequencePoints>
            </Method>
          </Methods>
        </Class>
      </Classes>
    </Module>
  </Modules>
</CoverageSession>
"#;

    #[test]
    fn parses_and_merges_opencover() {
        let m = parse_many(&[("EditMode.xml".into(), SAMPLE.into())]).unwrap();
        let w = &m.files["Assets/_Project/Scripts/Core/Wallet.cs"];
        assert_eq!((w.covered, w.total), (2, 4));
        assert_eq!(m.files["Assets/_Project/Scripts/Core/Timer.cs"], FileLines { covered: 1, total: 1 });
        assert_eq!((m.lines_covered, m.lines_total), (3, 5));
        assert!((m.pct() - 60.0).abs() < 1e-9);
        assert_eq!(m.classes["Game.Core.Wallet"], (1, 2));
        // a PlayMode run that hits Spend: lines merge (covered in either run counts)
        let play = SAMPLE.replace("vc=\"0\" uspid=\"3\"", "vc=\"4\" uspid=\"3\"");
        let both = parse_many(&[("EditMode.xml".into(), SAMPLE.into()), ("PlayMode.xml".into(), play)]).unwrap();
        assert_eq!(both.files["Assets/_Project/Scripts/Core/Wallet.cs"].covered, 3);
        assert_eq!(both.sources.len(), 2);
        assert!(parse_many(&[("x".into(), "<Nope/>".into())]).is_err());
        assert_eq!(project_relative("D:\\P\\Assets\\A.cs"), "Assets/A.cs");
    }

    #[test]
    fn finds_the_newest_run_and_builds_the_command() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        assert!(load(r).unwrap().is_none());
        std::fs::create_dir_all(r.join("CodeCoverage/MyGame-opencov/EditMode")).unwrap();
        std::fs::write(r.join("CodeCoverage/MyGame-opencov/EditMode/TestCoverageResults_0000.xml"), SAMPLE).unwrap();
        assert_eq!(load(r).unwrap().unwrap().lines_total, 5, "package default folder");
        let old = new_run_dir(r, 1_000);
        let new = new_run_dir(r, 2_000);
        for (dir, body) in [(&old, SAMPLE.to_string()), (&new, SAMPLE.replace("vc=\"2\"", "vc=\"0\""))] {
            std::fs::create_dir_all(dir.join("x-opencov/EditMode")).unwrap();
            std::fs::write(dir.join("x-opencov/EditMode/TestCoverageResults_0000.xml"), body).unwrap();
        }
        assert_eq!(load(r).unwrap().unwrap().lines_covered, 2, "only the newest studio run");
        let a = measure_args(Path::new("/p"), Platform::PlayMode, Path::new("/p/cov"), Path::new("/p/t.xml"), Path::new("/p/l.log"), &["Game.Core".into(), "Game.Gameplay".into()]);
        let s = a.join(" ");
        assert!(s.contains("-runTests -testPlatform PlayMode") && s.contains("-debugCodeOptimization -enableCodeCoverage -coverageResultsPath /p/cov"), "{s}");
        assert!(s.contains("assemblyFilters:+Game.Core,+Game.Gameplay;pathFilters:-**/Tests/**"), "{s}");
        assert!(measure_args(Path::new("/p"), Platform::EditMode, Path::new("c"), Path::new("t"), Path::new("l"), &[]).join(" ").contains("assemblyFilters:+<assets>"));
        assert!(!package_installed(r));
        std::fs::create_dir_all(r.join("Packages")).unwrap();
        std::fs::write(r.join("Packages/manifest.json"), r#"{"dependencies":{"com.unity.testtools.codecoverage":"1.2.6"}}"#).unwrap();
        assert!(package_installed(r));
    }
}
