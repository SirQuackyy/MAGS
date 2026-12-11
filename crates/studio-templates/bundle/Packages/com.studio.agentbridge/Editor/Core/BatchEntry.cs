using System;
using System.IO;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Headless entry point used when no Editor has the project open:
    /// <code>
    /// Unity.exe -batchmode -nographics -projectPath &lt;path&gt;
    ///   -executeMethod Studio.AgentBridge.BatchEntry.Run
    ///   -agentbridgeRequest &lt;request.json&gt; -agentbridgeResponse &lt;response.json&gt;
    ///   -logFile &lt;log&gt;
    /// </code>
    /// Do not pass <c>-quit</c>: the Editor keeps ticking until the command (including async
    /// jobs that enter play mode) completes, then exits with 0 (ok), 1 (command failed) or
    /// 2 (usage error).
    /// Pass <c>-agentbridgeServe</c> instead to keep a batch-mode Editor answering the mailbox.
    /// </summary>
    public static class BatchEntry
    {
        public static void Run()
        {
            string request = GetArg("-agentbridgeRequest");
            string response = GetArg("-agentbridgeResponse");
            if (string.IsNullOrEmpty(request) || string.IsNullOrEmpty(response))
            {
                Debug.LogError("[AgentBridge] BatchEntry.Run requires -agentbridgeRequest <file> and -agentbridgeResponse <file>");
                EditorApplication.Exit(2);
                return;
            }
            try
            {
                Bridge.RunBatchRequest(Path.GetFullPath(request), Path.GetFullPath(response));
            }
            catch (Exception e)
            {
                Debug.LogError("[AgentBridge] batch request failed: " + e);
                Bridge.WriteResponseNow(Path.GetFullPath(response),
                    Bridge.BuildResponse("batch", false, null, Bridge.Describe(e), null, 0));
                EditorApplication.Exit(1);
            }
        }

        internal static string GetArg(string name)
        {
            string[] args = Environment.GetCommandLineArgs();
            for (int i = 0; i < args.Length - 1; i++)
            {
                if (string.Equals(args[i], name, StringComparison.OrdinalIgnoreCase)) return args[i + 1];
            }
            return null;
        }

        internal static bool HasArg(string name)
        {
            foreach (string a in Environment.GetCommandLineArgs())
            {
                if (string.Equals(a, name, StringComparison.OrdinalIgnoreCase)) return true;
            }
            return false;
        }
    }
}
