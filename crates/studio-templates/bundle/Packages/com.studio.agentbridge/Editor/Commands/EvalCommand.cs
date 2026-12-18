using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Executes a C# snippet inside the running Editor without a domain reload.
    /// Strategy 1: Roslyn scripting (Microsoft.CodeAnalysis.CSharp.Scripting) when those
    /// DLLs are loaded in the Editor — fastest, supports a trailing expression as the result.
    /// Strategy 2: compile a wrapper class with the Roslyn compiler bundled with the Unity
    /// Editor into Library/AgentBridge/eval/&lt;id&gt;.dll and load it.
    /// Snippets run on the main thread; do not <c>await</c> inside them.
    /// </summary>
    internal static class EvalCommand
    {
        static readonly string[] DefaultUsings =
        {
            "System", "System.Linq", "System.Collections.Generic", "UnityEngine", "UnityEditor",
            "UnityEngine.SceneManagement", "UnityEditor.SceneManagement",
        };

        static readonly Regex UsingPattern = new Regex(@"^(static\s+)?[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)*$");

        [CliCommand("eval", AllowWhilePlaying = true, Description = "Run a C# snippet in the Editor and return its value.")]
        public static object Run(JObject args)
        {
            string code = CliArgs.RequireStr(args, "code");
            string[] extra = CliArgs.StrArray(args, "usings") ?? new string[0];
            foreach (string u in extra)
            {
                if (!UsingPattern.IsMatch(u.Trim())) throw new CliException("invalid using directive: " + u);
            }
            string[] usings = DefaultUsings.Concat(extra.Select(u => u.Trim())).Distinct().ToArray();

            object value;
            string compiler;
            if (!RoslynScripting.TryEvaluate(code, usings, out value))
            {
                value = CscEval.Evaluate(code, usings, out compiler);
            }
            else
            {
                compiler = "roslyn-scripting";
            }

            return new JObject
            {
                ["value"] = JsonValue.From(value),
                ["valueType"] = value != null ? value.GetType().FullName : null,
                ["compiler"] = compiler,
            };
        }

        /// <summary>Deletes eval DLLs from previous domains (they are no longer loaded).</summary>
        internal static void PurgeStaleArtifacts()
        {
            try
            {
                if (!Directory.Exists(BridgePaths.Eval)) return;
                foreach (string f in Directory.GetFiles(BridgePaths.Eval)) AtomicFile.TryDelete(f);
            }
            catch (Exception)
            {
                // locked files are removed next time
            }
        }

        internal static IEnumerable<Assembly> ReferenceableAssemblies()
        {
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            string evalDir = Path.GetFullPath(BridgePaths.Eval);
            foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
            {
                if (a.IsDynamic) continue;
                string location;
                try
                {
                    location = a.Location;
                }
                catch (Exception)
                {
                    continue;
                }
                if (string.IsNullOrEmpty(location) || !File.Exists(location)) continue;
                if (ProjectPaths.IsUnder(Path.GetFullPath(location), evalDir)) continue;
                string name = a.GetName().Name;
                if (!seen.Add(name)) continue;
                yield return a;
            }
        }
    }

    /// <summary>Reflection-only binding to Microsoft.CodeAnalysis.CSharp.Scripting (optional dependency).</summary>
    internal static class RoslynScripting
    {
        static bool s_probed;
        static Type s_csharpScript;
        static Type s_scriptOptions;

        static void Probe()
        {
            if (s_probed) return;
            s_probed = true;
            foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                string n = asm.GetName().Name;
                if (n == "Microsoft.CodeAnalysis.CSharp.Scripting")
                    s_csharpScript = asm.GetType("Microsoft.CodeAnalysis.CSharp.Scripting.CSharpScript", false);
                else if (n == "Microsoft.CodeAnalysis.Scripting")
                    s_scriptOptions = asm.GetType("Microsoft.CodeAnalysis.Scripting.ScriptOptions", false);
            }
        }

        /// <summary>False when Roslyn scripting is not installed. Throws CliException on compile/runtime errors.</summary>
        public static bool TryEvaluate(string code, string[] usings, out object value)
        {
            value = null;
            Probe();
            if (s_csharpScript == null || s_scriptOptions == null) return false;

            MethodInfo evaluate = s_csharpScript.GetMethods(BindingFlags.Public | BindingFlags.Static)
                .FirstOrDefault(m => m.Name == "EvaluateAsync" && !m.IsGenericMethodDefinition &&
                                     m.GetParameters().Length == 5 && m.GetParameters()[0].ParameterType == typeof(string));
            PropertyInfo defaultOptions = s_scriptOptions.GetProperty("Default", BindingFlags.Public | BindingFlags.Static);
            MethodInfo withReferences = s_scriptOptions.GetMethods(BindingFlags.Public | BindingFlags.Instance)
                .FirstOrDefault(m => m.Name == "WithReferences" && m.GetParameters().Length == 1 &&
                                     m.GetParameters()[0].ParameterType == typeof(IEnumerable<Assembly>));
            MethodInfo withImports = s_scriptOptions.GetMethods(BindingFlags.Public | BindingFlags.Instance)
                .FirstOrDefault(m => m.Name == "WithImports" && m.GetParameters().Length == 1 &&
                                     m.GetParameters()[0].ParameterType == typeof(IEnumerable<string>));
            if (evaluate == null || defaultOptions == null || withReferences == null || withImports == null) return false;

            try
            {
                object options = defaultOptions.GetValue(null, null);
                options = withReferences.Invoke(options, new object[] { EvalCommand.ReferenceableAssemblies().ToArray() });
                options = withImports.Invoke(options, new object[] { usings.Where(u => !u.StartsWith("static ", StringComparison.Ordinal)).ToArray() });
                var task = (Task<object>)evaluate.Invoke(null, new object[] { code, options, null, null, CancellationToken.None });
                value = task.GetAwaiter().GetResult();
                return true;
            }
            catch (Exception e)
            {
                Exception inner = e;
                while ((inner is TargetInvocationException || inner is AggregateException) && inner.InnerException != null)
                    inner = inner.InnerException;
                if (inner.GetType().Name == "CompilationErrorException") throw new CliException("compile error:\n" + inner.Message);
                ExceptionDispatchInfo.Capture(inner).Throw();
                throw;
            }
        }
    }

    /// <summary>Compiles snippets with the C# compiler bundled in the Unity Editor installation.</summary>
    internal static class CscEval
    {
        sealed class Compiler
        {
            public string FileName;
            public string ArgumentPrefix;
            public string Label;
        }

        static Compiler s_compiler;
        static bool s_located;

        public static object Evaluate(string code, string[] usings, out string compilerLabel)
        {
            Compiler compiler = Locate();
            if (compiler == null)
            {
                throw new CliException(
                    "no C# compiler is available for eval. Either install the Roslyn scripting DLLs " +
                    "(Microsoft.CodeAnalysis.CSharp.Scripting, see the package README) or make sure the Unity install contains " +
                    "a complete DotNetSdk under Resources/Scripting, DotNetSdkRoslyn with NetCoreRuntime, or MonoBleedingEdge's csc.exe.");
            }
            compilerLabel = compiler.Label;

            Directory.CreateDirectory(BridgePaths.Eval);
            string id = "E" + Guid.NewGuid().ToString("N");
            bool expression = LooksLikeExpression(code, out string statements, out string tail);
            string output;
            string dll = Compile(compiler, id, usings, Body(statements, tail, expression), out output);
            if (dll == null && expression && (output.Contains("CS0029") || output.Contains("CS0030") || output.Contains("void")))
            {
                // The trailing expression was void (e.g. Debug.Log("x")); run it as a statement instead.
                id = "E" + Guid.NewGuid().ToString("N");
                dll = Compile(compiler, id, usings, Body(code.TrimEnd() + ";", null, false), out output);
            }
            if (dll == null) throw new CliException("compile error:\n" + ExtractErrors(output));

            Assembly asm = Assembly.LoadFile(dll);
            Type type = asm.GetType("AgentEval." + id, true);
            MethodInfo run = type.GetMethod("Run", BindingFlags.Public | BindingFlags.Static);
            try
            {
                return run.Invoke(null, null);
            }
            catch (TargetInvocationException e) when (e.InnerException != null)
            {
                ExceptionDispatchInfo.Capture(e.InnerException).Throw();
                throw;
            }
        }

        static bool LooksLikeExpression(string code, out string statements, out string tail)
        {
            string trimmed = code.Trim();
            statements = trimmed;
            tail = null;
            if (trimmed.EndsWith(";", StringComparison.Ordinal) || trimmed.EndsWith("}", StringComparison.Ordinal)) return false;
            int cut = Math.Max(trimmed.LastIndexOf(';'), trimmed.LastIndexOf('}'));
            statements = cut >= 0 ? trimmed.Substring(0, cut + 1) : "";
            tail = trimmed.Substring(cut + 1).Trim();
            return tail.Length > 0;
        }

        static string Body(string statements, string tail, bool expression)
        {
            var sb = new StringBuilder();
            sb.Append(statements).Append('\n');
            if (expression) sb.Append("return (object)(").Append(tail).Append(");\n");
            else sb.Append("#line hidden\nreturn null;\n");
            return sb.ToString();
        }

        static string Compile(Compiler compiler, string id, string[] usings, string body, out string output)
        {
            string src = Path.Combine(BridgePaths.Eval, id + ".cs");
            string dll = Path.Combine(BridgePaths.Eval, id + ".dll");
            string rsp = Path.Combine(BridgePaths.Eval, id + ".rsp");

            var code = new StringBuilder();
            foreach (string u in usings) code.Append("using ").Append(u).Append(";\n");
            code.Append("namespace AgentEval {\n");
            code.Append("public static class ").Append(id).Append(" {\n");
            code.Append("public static object Run() {\n");
            code.Append("#line 1 \"eval\"\n");
            code.Append(body);
            code.Append("#line default\n");
            code.Append("}\n}\n}\n");
            File.WriteAllText(src, code.ToString(), AtomicFile.Utf8NoBom);

            var args = new StringBuilder();
            args.AppendLine("-target:library");
            args.AppendLine("-nologo");
            args.AppendLine("-nostdlib+");
            args.AppendLine("-noconfig");
            args.AppendLine("-optimize-");
            args.AppendLine("-langversion:latest");
            args.AppendLine("-nowarn:0162,0168,0219,1701,1702,1705");
            args.AppendLine("-out:" + Quote(dll));
            foreach (Assembly a in EvalCommand.ReferenceableAssemblies()) args.AppendLine("-r:" + Quote(a.Location));
            args.AppendLine(Quote(src));
            File.WriteAllText(rsp, args.ToString(), AtomicFile.Utf8NoBom);

            try
            {
                int exit = RunProcess(compiler.FileName, compiler.ArgumentPrefix + " @" + Quote(rsp), 60000, out output);
                return exit == 0 && File.Exists(dll) ? dll : null;
            }
            finally
            {
                AtomicFile.TryDelete(src);
                AtomicFile.TryDelete(rsp);
            }
        }

        static string Quote(string path) => "\"" + path.Replace("\"", "\\\"") + "\"";

        static string ExtractErrors(string output)
        {
            var lines = output.Split('\n').Select(l => l.TrimEnd('\r')).Where(l => l.Contains("error CS")).ToList();
            return lines.Count > 0 ? string.Join("\n", lines.Take(30)) : output.Trim();
        }

        static int RunProcess(string fileName, string arguments, int timeoutMs, out string output)
        {
            var psi = new ProcessStartInfo(fileName, arguments)
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                WorkingDirectory = BridgePaths.Eval,
            };
            psi.EnvironmentVariables["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1";
            psi.EnvironmentVariables["DOTNET_NOLOGO"] = "1";

            var sb = new StringBuilder();
            using (var p = new Process { StartInfo = psi })
            {
                p.OutputDataReceived += (_, e) => { if (e.Data != null) lock (sb) sb.AppendLine(e.Data); };
                p.ErrorDataReceived += (_, e) => { if (e.Data != null) lock (sb) sb.AppendLine(e.Data); };
                p.Start();
                p.BeginOutputReadLine();
                p.BeginErrorReadLine();
                if (!p.WaitForExit(timeoutMs))
                {
                    try { p.Kill(); }
                    catch (Exception) { /* already exited */ }
                    throw new CliException("the C# compiler timed out after " + timeoutMs + " ms");
                }
                p.WaitForExit(); // flush async output
                lock (sb) output = sb.ToString();
                return p.ExitCode;
            }
        }

        // Unity 6.5 ships the SDK under Resources/Scripting on macOS.
        // Use the matching host from the same Editor even when PATH contains another SDK.
        static Compiler BundledSdk(string contents, bool windows)
        {
            foreach (string root in new[] {
                Path.Combine(contents, "Resources", "Scripting"),
                Path.Combine(contents, "Scripting"),
                contents
            })
            {
                string home = Path.Combine(root, "DotNetSdk");
                string host = Path.Combine(home, windows ? "dotnet.exe" : "dotnet");
                string sdk = Path.Combine(home, "sdk");
                if (!File.Exists(host) || !Directory.Exists(sdk)) continue;
                string[] versions;
                try { versions = Directory.GetDirectories(sdk); }
                catch (IOException) { continue; }
                catch (UnauthorizedAccessException) { continue; }
                Version newest = null;
                string compiler = null;
                foreach (string dir in versions)
                {
                    if (!Version.TryParse(Path.GetFileName(dir), out var version) ||
                        (newest != null && version <= newest)) continue;
                    string file = Path.Combine(dir, "Roslyn", "bincore", "csc.dll");
                    if (!File.Exists(file)) continue;
                    newest = version;
                    compiler = file;
                }
                if (compiler != null)
                    return new Compiler { FileName = host, ArgumentPrefix = Quote(compiler), Label = "csc (Unity SDK " + newest + ")" };
            }
            return null;
        }

        static Compiler Locate()
        {
            if (s_located) return s_compiler;
            s_located = true;
            bool windows = Application.platform == RuntimePlatform.WindowsEditor;
            string contents = EditorApplication.applicationContentsPath;
            string mono = Path.Combine(contents, "MonoBleedingEdge", "bin", windows ? "mono.exe" : "mono");

            // Unity 2021.2+: .NET SDK Roslyn hosted by the bundled .NET runtime.
            string cscDll = Path.Combine(contents, "DotNetSdkRoslyn", "csc.dll");
            string dotnet = Path.Combine(contents, "NetCoreRuntime", windows ? "dotnet.exe" : "dotnet");
            if (File.Exists(cscDll) && File.Exists(dotnet))
                return s_compiler = new Compiler { FileName = dotnet, ArgumentPrefix = Quote(cscDll), Label = "csc (DotNetSdkRoslyn)" };

            var sdk = BundledSdk(contents, windows);
            if (sdk != null) return s_compiler = sdk;

            // Older Editors: Tools/Roslyn/csc.exe (a .NET Framework executable).
            string toolsCsc = Path.Combine(contents, "Tools", "Roslyn", "csc.exe");
            if (File.Exists(toolsCsc))
            {
                if (windows) return s_compiler = new Compiler { FileName = toolsCsc, ArgumentPrefix = "", Label = "csc (Tools/Roslyn)" };
                if (File.Exists(mono)) return s_compiler = new Compiler { FileName = mono, ArgumentPrefix = Quote(toolsCsc), Label = "csc (Tools/Roslyn via mono)" };
            }

            // MonoBleedingEdge's csc.exe hosted by the bundled mono.
            string monoCsc = Path.Combine(contents, "MonoBleedingEdge", "lib", "mono", "4.5", "csc.exe");
            if (File.Exists(monoCsc) && File.Exists(mono))
                return s_compiler = new Compiler { FileName = mono, ArgumentPrefix = Quote(monoCsc), Label = "csc (MonoBleedingEdge)" };

            return s_compiler = null;
        }
    }
}
