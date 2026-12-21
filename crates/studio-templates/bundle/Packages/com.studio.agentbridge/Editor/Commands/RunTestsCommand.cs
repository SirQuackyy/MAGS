using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.TestTools.TestRunner.Api;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static class RunTestsCommand
    {
        [CliCommand("run_tests", Exclusive = true, Description = "Run Unity Test Framework EditMode or PlayMode tests.")]
        public static object Run(JObject args)
        {
            string mode = CliArgs.Str(args, "mode", "EditMode");
            if (mode != "EditMode" && mode != "PlayMode") throw new CliException("mode must be EditMode or PlayMode");
            if (mode == "PlayMode") PlayModeHelper.EnsureScenesSaved(args);
            return CliAsync.Start<RunTestsJob>(new JObject { ["phase"] = "init", ["mode"] = mode });
        }
    }

    internal sealed class RunTestsJob : ICliJob
    {
        // RunFinished and exiting Play Mode both precede teardown. Batch completion
        // exits Unity immediately, so use the same guard as Unity's command-line
        // runner until it has restored the settings and removed the bootstrap scene.
        // Older test packages without this internal API retain the play-state guard.
        static readonly MethodInfo IsRunActive = typeof(TestRunnerApi).GetMethod(
            "IsRunActive", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic,
            null, Type.EmptyTypes, null);

        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                {
                    var filter = new Filter
                    {
                        testMode = (string)job.State["mode"] == "PlayMode" ? TestMode.PlayMode : TestMode.EditMode,
                    };
                    string expression = CliArgs.Str(job.Args, "filter");
                    if (!string.IsNullOrEmpty(expression))
                        filter.groupNames = expression.Split(';').Select(s => s.Trim()).Where(s => s.Length > 0).ToArray();
                    string[] assemblies = CliArgs.StrArray(job.Args, "assemblies");
                    if (assemblies != null && assemblies.Length > 0) filter.assemblyNames = assemblies;

                    job.Phase = "waiting-for-start";
                    job.Save(); // PlayMode runs reload the domain; the callbacks below find this job again.
                    TestRunCallbacks.Api.Execute(new ExecutionSettings(filter));
                    return;
                }
                case "waiting-for-start":
                case "running":
                case "waiting-for-editor":
                {
                    string failure = (string)job.State["runnerError"];
                    JToken result = job.State["result"];
                    if (string.IsNullOrEmpty(failure) && JUtil.IsNull(result)) return;
                    if (IsRunActive != null && (bool)IsRunActive.Invoke(null, null)) return;
                    if (!string.IsNullOrEmpty(failure))
                    {
                        job.Fail(failure);
                        return;
                    }
                    if (!PlayModeHelper.IsStopped) return;
                    job.Complete(result);
                    return;
                }
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            // The Test Runner API has no portable cancel; leave play mode so the Editor is usable again.
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }

        internal static JObject Summarize(ITestResultAdaptor result, string mode)
        {
            var failures = new JArray();
            CollectFailures(result, failures);
            if (failures.Count == 0 && result.FailCount > 0)
            {
                failures.Add(new JObject { ["name"] = result.FullName, ["message"] = result.Message, ["stack"] = result.StackTrace });
            }
            return new JObject
            {
                ["mode"] = mode,
                ["passed"] = result.PassCount,
                ["failed"] = result.FailCount,
                ["skipped"] = result.SkipCount,
                ["inconclusive"] = result.InconclusiveCount,
                ["durationS"] = Math.Round(result.Duration, 3),
                ["failures"] = failures,
            };
        }

        static void CollectFailures(ITestResultAdaptor node, JArray failures)
        {
            if (failures.Count >= 200) return;
            if (!node.HasChildren)
            {
                if (node.TestStatus == TestStatus.Failed)
                {
                    failures.Add(new JObject
                    {
                        ["name"] = node.FullName,
                        ["message"] = node.Message,
                        ["stack"] = node.StackTrace,
                    });
                }
                return;
            }
            foreach (ITestResultAdaptor child in node.Children) CollectFailures(child, failures);
        }
    }

    /// <summary>
    /// Callbacks must be registered from an [InitializeOnLoad] constructor so they are
    /// re-attached after the domain reload that a PlayMode run performs.
    /// </summary>
    [InitializeOnLoad]
    internal static class TestRunCallbacks
    {
        internal static readonly TestRunnerApi Api;

        static TestRunCallbacks()
        {
            Api = ScriptableObject.CreateInstance<TestRunnerApi>();
            Api.hideFlags = HideFlags.HideAndDontSave;
            Api.RegisterCallbacks(new Callbacks());
        }

        sealed class Callbacks : IErrorCallbacks
        {
            static CliJobContext Current()
            {
                return JobStore.FindActive("run_tests", j =>
                    (j.Phase == "waiting-for-start" || j.Phase == "running") &&
                    JUtil.IsNull(j.State["runnerError"]) && JUtil.IsNull(j.State["result"]));
            }

            // Unity may signal setup/build failures through OnError without
            // ever sending RunFinished. Persist the verdict for the next tick.
            public void OnError(string message)
            {
                CliJobContext job = Current();
                if (job == null) return;
                job.State["runnerError"] = "Unity Test Runner failed (" + job.Phase + "): " +
                    (string.IsNullOrEmpty(message) ? "no details provided" : message);
                job.Save();
            }

            public void RunStarted(ITestAdaptor testsToRun)
            {
                CliJobContext job = Current();
                if (job == null) return;
                job.Phase = "running";
                job.Save();
            }

            public void RunFinished(ITestResultAdaptor result)
            {
                try
                {
                    CliJobContext job = Current();
                    if (job == null) return;
                    job.State["result"] = RunTestsJob.Summarize(result, (string)job.State["mode"]);
                    job.Phase = "waiting-for-editor";
                    job.Save();
                }
                catch (Exception e)
                {
                    OnError("Could not summarize test results: " + e.Message);
                }
            }

            public void TestStarted(ITestAdaptor test)
            {
            }

            public void TestFinished(ITestResultAdaptor result)
            {
            }
        }
    }
}
