"""Compile and exercise the shipping pure bake guards with a local .NET 8 SDK only."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, required=True, help="SDK root containing dotnet and packs")
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    source = here.parents[2] / "crates/studio-templates/bundle/Packages/com.studio.agentbridge/Editor"
    sdk = args.sdk.resolve(strict=True)
    dotnet = sdk / ("dotnet.exe" if os.name == "nt" else "dotnet")
    tools = sorted((sdk / "sdk").glob("8.0.*/Roslyn/bincore/csc.dll"))[-1]
    refs = sorted((sdk / "packs/Microsoft.NETCore.App.Ref").glob("8.0.*/ref/net8.0"))[-1]
    with tempfile.TemporaryDirectory(prefix="mags-bake-") as scratch:
        env = dict(os.environ, HOME=scratch, DOTNET_CLI_HOME=scratch, DOTNET_CLI_TELEMETRY_OPTOUT="1",
                   TMP=scratch, TEMP=scratch, TMPDIR=scratch, DOTNET_NOLOGO="1")
        temp = Path(scratch)
        shutil.copyfile(tools.parents[2] / "Newtonsoft.Json.dll", temp / "Newtonsoft.Json.dll")
        (temp / "Check.runtimeconfig.json").write_text(
            '{"runtimeOptions":{"tfm":"net8.0","framework":{"name":"Microsoft.NETCore.App","version":"8.0.0"}}}')
        subprocess.run([dotnet, tools, "-nologo", "-nostdlib+", "-langversion:9.0",
                        "-define:UNITY_6000_0_OR_NEWER", "-target:exe", "-out:Check.dll",
                        "-r:Newtonsoft.Json.dll", *["-r:" + str(r) for r in sorted(refs.glob("*.dll"))],
                        source / "Core/CliCommandAttribute.cs", source / "Commands/LightingBakeGuards.cs",
                        here / "GuardChecks.cs"], cwd=temp, env=env, check=True, timeout=45)
        subprocess.run([dotnet, "Check.dll"], cwd=temp, env=env, check=True, timeout=30)


if __name__ == "__main__":
    main()
