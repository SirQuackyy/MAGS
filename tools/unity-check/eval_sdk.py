"""Run the bridge's CscEval on the macOS Editor's bundled Mono and SDK, without opening a project."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile


def run(contents: Path, command: Path) -> None:
    scripting = contents / "Resources/Scripting"
    mono = scripting / "MonoBleedingEdge/bin/mono"
    compiler = scripting / "MonoBleedingEdge/lib/mono/4.5/csc.exe"
    src = command.read_text()
    # Only substitute Editor services that require a running project. Use the
    # production locator, process invocation, wrapper generation and DLL loader.
    start = src.index("    internal static class CscEval")
    harness = r"""
using System;
using System.IO;
using System.Diagnostics;
using System.Linq;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Text;
namespace Studio.AgentBridge {
    enum RuntimePlatform { OSXEditor, WindowsEditor }
    static class Application { public static RuntimePlatform platform = RuntimePlatform.OSXEditor; }
    static class EditorApplication { public static string applicationContentsPath; }
    static class BridgePaths { public static string Eval => Path.GetFullPath("eval output"); }
    class CliException : Exception { public CliException(string s) : base(s) {} }
    static class AtomicFile {
        public static Encoding Utf8NoBom => new UTF8Encoding(false);
        public static void TryDelete(string path) { File.Delete(path); }
    }
    static class EvalCommand {
        public static Assembly[] ReferenceableAssemblies() => new[] { typeof(object).Assembly };
    }
    static class Probe {
        static void Main(string[] args) {
            EditorApplication.applicationContentsPath = args[0];
            var value = CscEval.Evaluate("6 * 7", new[] { "System" }, out var compiler);
            if (!Equals(value, 42) || !compiler.StartsWith("csc (Unity SDK ")) throw new Exception(compiler);
            Console.WriteLine(compiler + " yielded " + value);
        }
    }
"""
    with tempfile.TemporaryDirectory(prefix="MAGS SDK check ") as folder:
        root = Path(folder)
        (root / "Probe.cs").write_text(harness + src[start:])
        env = dict(os.environ, DOTNET_CLI_HOME=folder, DOTNET_CLI_TELEMETRY_OPTOUT="1")
        subprocess.run([mono, compiler, "-nologo", "Probe.cs"], cwd=root, env=env, check=True)
        for path in (contents, contents / "Resources", scripting):
            subprocess.run([mono, "Probe.exe", path], cwd=root, env=env, timeout=80, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("contents", type=Path, help="Unity.app/Contents")
    default = Path(__file__).resolve().parents[2] / "crates/studio-templates/bundle/Packages"
    parser.add_argument("--command", type=Path, default=default / "com.studio.agentbridge/Editor/Commands/EvalCommand.cs")
    args = parser.parse_args()
    run(args.contents.resolve(), args.command)
