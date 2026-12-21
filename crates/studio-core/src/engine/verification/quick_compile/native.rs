//! Read only a sealed, inert compiler seed. Never point the scheduler or
//! Editor at the seed. Each attempt goes through the normal Git export.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

const EXE: &str = "/Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app/Contents/MacOS/Unity";
pub(super) const EDITOR: &str = "0befd8a598b51a3ffa4c8cdc3162e6477c6c73c658b4e4a1c924632ffbb4de82";
const VERSION: &str = "6000.5.10f1 (3bd4f66ad299)";
const BRIDGE: &str = "Packages/com.studio.agentbridge/package.json";
const PACKAGE_META: &str = "Packages/com.studio.agentbridge/package.json.meta";
const LOCK: &str = "Packages/packages-lock.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    editor: String,
    files: BTreeMap<String, String>,
}

pub(super) struct Seed {
    seal: String,
    files: BTreeMap<String, Vec<u8>>,
}

fn regular(path: &Path) -> Result<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = options.open(path)?;
    let m = f.metadata()?;
    ensure!(
        m.is_file() && m.len() <= 4 << 20,
        "Not a bounded regular seed file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.nlink() == 1, "Seed files cannot have other owners");
    }
    let mut data = Vec::new();
    f.take(m.len() + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == m.len(), "Changed seed input");
    Ok(data)
}

fn expected(name: &str, data: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(data)?;
    ensure!(!text.is_empty(), "Missing fixture input");
    match name {
        SOURCE => ensure!(text=="class A {}\n"),
        "Assets/_Project.meta"|"Assets/_Project/Scripts.meta"|"Assets/_Project/Scripts/A.cs.meta" => (),
        "Packages/manifest.json" => ensure!(text=="{\"dependencies\":{}}\n"),
        BRIDGE => ensure!(text=="{\"name\":\"com.studio.agentbridge\",\"version\":\"0.0.1\",\"displayName\":\"Inert compile fixture\"}\n"),
        PACKAGE_META => {
            let guid = text.strip_prefix("fileFormatVersion: 2\nguid: ")
                .and_then(|v| v.strip_suffix(concat!(
                    "\nPackageManifestImporter:\n  externalObjects: {}\n  userData: \n",
                    "  assetBundleName: \n  assetBundleVariant: \n"
                ))).context("Unexpected embedded package importer")?;
            ensure!(guid.len() == 32 && guid.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
                "Invalid package importer identity");
        }
        LOCK => {
            let lock:Value=serde_json::from_str(text)?;
            for (name,item) in lock["dependencies"].as_object().context("Missing dependency list")? {
                ensure!(name=="com.studio.agentbridge" && item["source"]=="embedded"
                    && item["version"]=="file:com.studio.agentbridge" && item["dependencies"]==json!({}),
                    "Unexpected dependency");
            }
        }
        MARKER => ensure!(text==TAG),
        "ProjectSettings/ProjectVersion.txt" => ensure!(text==format!(
            "m_EditorVersion: 6000.5.10f1\nm_EditorVersionWithRevision: {VERSION}\n")),
        "ProjectSettings/SceneTemplateSettings.json"=> (),
        _ => {
            let key = name.strip_prefix("ProjectSettings/").and_then(|s|s.strip_suffix(".asset")).context("Unrecognized file in seed")?;
            ensure!("AudioManager ClusterInputManager DynamicsManager EditorBuildSettings EditorSettings GraphicsSettings InputManager MemorySettings MultiplayerManager NavMeshAreas PackageManagerSettings Physics2DSettings PhysicsCoreProjectSettings2D PresetManager ProjectAuditorSettings ProjectSettings QualitySettings TagManager TimeManager UnityConnectSettings VFXManager VersionControlSettings"
                .split_ascii_whitespace().any(|n| n==key),"Unrecognized project setting");
        }
    }
    Ok(())
}

fn hash(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Seed {
    pub(super) fn load() -> Result<Self> {
        ensure!(
            cfg!(all(target_os = "macos", target_arch = "aarch64")),
            "Requires a local arm64 Mac"
        );
        let dir = PathBuf::from(
            std::env::var_os("MAGS_QUICK_UNITY_SEED")
                .context("Set the explicit QuickCompile path")?,
        );
        ensure!(dir.is_absolute() && dir.ends_with("QuickCompile") && dir.canonicalize()? == dir);
        for p in dir.ancestors() {
            ensure!(
                !p.join(".git").try_exists()?
                    && !p.join("ProjectSettings/ProjectVersion.txt").try_exists()?
            );
        }
        let fence = dir.join(".mags-quick-compile-network-fence");
        ensure!(
            fs::symlink_metadata(&fence)?.is_file()
                && matches!(fs::File::open(fence), Err(e) if e.kind()==std::io::ErrorKind::PermissionDenied),
            "Run this single test in the supplied loopback-only profile"
        );
        let lab = dir.join("Lab");
        ensure!(lab.canonicalize()? == lab && regular(&lab.join(".mags-disposable"))?.is_empty());
        for e in fs::read_dir(&lab)? {
            let e = e?;
            if e.file_name() == ".mags-disposable" {
                continue;
            }
            ensure!(
                e.file_type()?.is_dir()
                    && matches!(
                        e.file_name().to_str(),
                        Some(
                            "Assets"
                                | "Packages"
                                | "ProjectSettings"
                                | "Library"
                                | "UserSettings"
                                | "Temp"
                                | "obj"
                                | "Logs"
                        )
                    ),
                "Unexpected Lab entry"
            );
        }
        ensure!(
            !lab.join("Temp/UnityLockfile").try_exists()?,
            "Close the compiler seed first"
        );
        let seal = std::env::var("MAGS_QUICK_UNITY_SEAL")?;
        let raw = regular(&dir.join("seed.json"))?;
        ensure!(hash(&raw) == seal, "Unreviewed seed");
        let manifest: Manifest = serde_json::from_slice(&raw)?;
        ensure!(manifest.editor == EDITOR && manifest.files.len() <= 64);
        let mut files = BTreeMap::new();
        for root in ["Assets", "Packages", "ProjectSettings"] {
            for entry in walkdir::WalkDir::new(lab.join(root)).follow_root_links(false) {
                let entry = entry?;
                let name = entry
                    .path()
                    .strip_prefix(&lab)?
                    .to_str()
                    .context("Invalid input name")?;
                if entry.file_type().is_dir() {
                    ensure!(
                        matches!(
                            name,
                            "Assets"
                                | "Assets/_Project"
                                | "Assets/_Project/Scripts"
                                | "Packages"
                                | "Packages/com.studio.agentbridge"
                                | "ProjectSettings"
                        ),
                        "Unexpected directory"
                    );
                    continue;
                }
                ensure!(entry.file_type().is_file(), "Linked or special seed input");
                let digest = manifest.files.get(name).context("Unexpected seed input")?;
                let data = regular(entry.path())?;
                expected(name, &data)?;
                ensure!(
                    hash(&data) == *digest && files.insert(name.to_owned(), data).is_none(),
                    "Changed input"
                );
            }
        }
        ensure!(files.len() == manifest.files.len());
        for name in [
            SOURCE,
            MARKER,
            BRIDGE,
            PACKAGE_META,
            "Packages/manifest.json",
            "ProjectSettings/ProjectSettings.asset",
            "ProjectSettings/ProjectVersion.txt",
            "Assets/_Project.meta",
            "Assets/_Project/Scripts.meta",
            "Assets/_Project/Scripts/A.cs.meta",
        ] {
            ensure!(files.contains_key(name), "Incomplete seed");
        }
        let exe = Path::new(EXE);
        ensure!(exe.canonicalize()? == exe && review::sha256_file(exe)? == EDITOR);
        ensure!(
            sdk()?
                == exe
                    .ancestors()
                    .nth(2)
                    .unwrap()
                    .join("Resources/Scripting/DotNetSdk")
        );
        Ok(Self { seal, files })
    }

    pub(super) fn install(&self, root: &Path, cfg: &mut StudioConfig) -> Result<()> {
        for (name, data) in &self.files {
            let target = root.join(name);
            if name == SOURCE {
                ensure!(fs::read(&target)? == *data);
                continue;
            }
            fs::create_dir_all(target.parent().unwrap())?;
            fs::File::create_new(target)?.write_all(data)?;
        }
        let exe = PathBuf::from(EXE);
        let selected = UnityBridge::new(root, Some(exe.clone())).launch_executable()?;
        ensure!(
            selected == exe && review::sha256_file(&selected)? == EDITOR,
            "Editor fallback is not permitted"
        );
        cfg.unity.version = "6000.5.10f1".into();
        cfg.unity.editor_path = Some(exe);
        Ok(())
    }

    pub(super) fn pin(&self, studio: &Studio, id: &str) -> Result<()> {
        // Reuse the verification runner's executable pin on this private DB
        // only. It rechecks the selected bytes before executing either export.
        studio
            .db
            .meta_set(&format!("upgrade-editor:{id}"), EDITOR)?;
        ensure!(studio.verification_editor(id)? == Path::new(EXE));
        Ok(())
    }

    pub(super) fn confirm(&self, log: &[u8], failure: bool) -> Result<()> {
        let text = String::from_utf8_lossy(log);
        ensure!(
            text.contains(VERSION)
                && text.contains(EXE)
                && text.contains("-batchmode")
                && text.contains("-nographics")
                && text.contains("-quit"),
            "Unexpected compiler identity"
        );
        if failure {
            ensure!(
                text.lines().any(|line| line.contains(SOURCE)
                    && line.contains("error CS0103")
                    && line.contains("MissingSpeed")),
                "Wrong failed compiler diagnostic"
            );
        } else {
            ensure!(
                !text.contains("error CS")
                    && text
                        .lines()
                        .any(|line| line.contains("Csc ") && line.contains("/Assembly-CSharp.dll")),
                "No Assembly-CSharp compilation observed in the fresh export"
            );
        }
        eprintln!(
            "MAGS_UNITY_COMPILER {}",
            json!({"seed":self.seal,"editor":EDITOR,"log":hash(log),
            "result":if failure {"CS0103"} else {"Passed"}})
        );
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test(flavor = "current_thread")]
#[ignore = "Requires a sealed disposable lab, signed 6000.5.10f1-arm64 and loopback-only isolation"]
async fn quick_edit_unity_compiler_recovery() -> Result<()> {
    for apply in [true, false] {
        let seed = Seed::load()?;
        timeout(Duration::from_secs(1200), exercise(apply, Some(&seed))).await??;
        ensure!(
            Seed::load()?.seal == seed.seal,
            "The seed moved during verification"
        );
    }
    Ok(())
}
