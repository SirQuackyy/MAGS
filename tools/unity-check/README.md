# tools/unity-check — verify the Unity C# without Unity

Two checks for the bundled `com.studio.agentbridge` package and the starter kits.

| script | what it proves | needs |
|---|---|---|
| `compile.py` | **Real compile** with Roslyn, the way the Editor compiles: asmdef discovery, references by name/GUID, `versionDefines`, `defineConstraints`, precompiled DLLs, Editor/Windows defines, C# 9. Dependency packages (Input System, Localization, URP, Test Framework…) are compiled from the Editor's own bundled sources (`--registry` fetches the rest from packages.unity.com, sha1-checked). Obsolete-API warnings (CS0618/CS0619/CS0612) fail target assemblies. | a Unity Editor's `Editor/Data` (any OS; the Linux tarball works) and a .NET 8 SDK |
| `api_check.py` | **Static triage**: `using` namespaces, `Type.Member` static accesses and `new`/`typeof`/attribute/base type names exist in Unity's XML API docs, the .NET reference docs, Newtonsoft docs, or the bundled package sources. Cannot see overloads, instance members or `#if` branches. | `Editor/Data` (+ optional .NET ref docs) — runs nothing it downloads |

```sh
# Editor/Data from a Unity install or the Linux tarball (managed parts only, ~3.5 GB):
curl -fsSL https://download.unity3d.com/download_unity/ea2b73bb28cf/LinuxEditorInstaller/Unity-6000.7.0f1.tar.xz \
  | xz -dc | tar -x --wildcards 'Editor/Data/Managed/*' 'Editor/Data/UnityReferenceAssemblies/*' \
      'Editor/Data/NetStandard/*' 'Editor/Data/Resources/PackageManager/*'

python3 tools/unity-check/compile.py --unity Editor/Data --unity-version 6000.7.0f1 --dotnet "$(command -v dotnet)" \
  --manifest full --package crates/studio-templates/bundle/Packages/com.studio.agentbridge \
  --assets crates/studio-templates/starter

python3 tools/unity-check/api_check.py --unity Editor/Data crates/studio-templates/bundle/Packages/com.studio.agentbridge/Editor
```

On Windows with Unity installed, point `--unity` at `C:\Program Files\Unity\Hub\Editor\<version>\Editor\Data`.
CI runs both against 2022.3, 6000.3 and 6000.7 (`.github/workflows/unity-csharp.yml`).

On a Mac with Unity 6.5, run the compiler fallback against the installed Mono and SDK.
The probe supplies the Editor path and a temporary output folder, then runs the
bridge's snippet compiler and checks the value returned by its generated assembly.
It does not launch the Editor or require a project.

```sh
python3 tools/unity-check/eval_sdk.py /Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app/Contents
```
