// Invoked only by a disposable, pinned MAGS validation export. This observer
// reads Unity's compilation graph and writes no project assets or settings.
using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEngine;

namespace Studio.AgentBridge
{
    public static class VerificationContext
    {
        [Serializable] private sealed class Graph
        {
            public int Version = 1;
            public string Target, Editor;
            public Unit[] EditorAssemblies, PlayerAssemblies;
            public Asset[] Assets;
        }

        [Serializable] private sealed class Unit
        {
            public string Name;
            public string[] Sources, Defines, References, Compiled;
        }

        [Serializable] private sealed class Asset
        {
            public string Path, Hash;
        }

        private static string Local(string path)
        {
            string root = System.IO.Path.GetFullPath(Application.dataPath).Replace('\\', '/').TrimEnd('/') + "/";
            string full = System.IO.Path.GetFullPath(path).Replace('\\', '/');
            return full.StartsWith(root, StringComparison.Ordinal) ? "Assets/" + full.Substring(root.Length) : null;
        }

        private static Unit[] Collect(AssembliesType kind)
        {
            return CompilationPipeline.GetAssemblies(kind).Select(assembly => new Unit
            {
                Name = assembly.name,
                Sources = assembly.sourceFiles.Select(Local).Where(s => s != null).OrderBy(s => s, StringComparer.Ordinal).ToArray(),
                Defines = assembly.defines.Distinct().OrderBy(s => s, StringComparer.Ordinal).ToArray(),
                References = assembly.assemblyReferences.Select(r => r.name).Distinct().OrderBy(s => s, StringComparer.Ordinal).ToArray(),
                Compiled = assembly.compiledAssemblyReferences.Select(Path.GetFileName).Distinct().OrderBy(s => s, StringComparer.Ordinal).ToArray()
            }).Where(a => a.Sources.Length > 0).OrderBy(a => a.Name, StringComparer.Ordinal).ToArray();
        }

        public static void Capture()
        {
            if (!Application.isBatchMode || Environment.GetEnvironmentVariable("MAGS_VERIFY_CONTEXT") != "1")
                throw new InvalidOperationException("Requires an isolated validation run");
            var graph = new Graph
            {
                Target = EditorUserBuildSettings.activeBuildTarget.ToString(),
                Editor = Application.unityVersion,
                EditorAssemblies = Collect(AssembliesType.Editor),
                PlayerAssemblies = Collect(AssembliesType.Player)
            };
            graph.Assets = graph.EditorAssemblies.Concat(graph.PlayerAssemblies)
                .SelectMany(a => a.Sources).Distinct().OrderBy(s => s, StringComparer.Ordinal)
                .Select(p => new Asset { Path = p, Hash = AssetDatabase.GetAssetDependencyHash(p).ToString() }).ToArray();
            string file = Path.Combine(Application.dataPath, "..", "Library", "MagsCompilerContext.json");
            using (var stream = new FileStream(file, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            using (var writer = new StreamWriter(stream, new System.Text.UTF8Encoding(false)))
                writer.Write(JsonUtility.ToJson(graph));
        }
    }
}
