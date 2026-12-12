using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>Window > Studio > Agent Bridge: heartbeat, queue depth, active jobs, recent commands.</summary>
    internal sealed class AgentBridgeWindow : EditorWindow
    {
        Vector2 _scroll;

        [MenuItem("Window/Studio/Agent Bridge")]
        static void Open()
        {
            GetWindow<AgentBridgeWindow>("MAGS Agent Bridge");
        }

        void OnInspectorUpdate()
        {
            Repaint();
        }

        void OnGUI()
        {
            EditorGUILayout.LabelField("Mailbox", BridgePaths.Root);
            EditorGUILayout.LabelField("Serving", Bridge.IsServing ? "yes" : "no (batch mode)");
            long age = Bridge.LastHeartbeatUtcMs > 0 ? Bridge.UtcNowMs() - Bridge.LastHeartbeatUtcMs : -1;
            EditorGUILayout.LabelField("Heartbeat", age < 0 ? "never" : age + " ms ago");
            EditorGUILayout.LabelField("Pending requests", CountFiles(BridgePaths.Inbox, "*.json").ToString());
            EditorGUILayout.LabelField("Commands", CommandRegistry.All.Count.ToString());

            EditorGUILayout.Space();
            EditorGUILayout.LabelField("Active jobs", EditorStyles.boldLabel);
            var jobs = JobStore.Active.ToList();
            if (jobs.Count == 0) EditorGUILayout.LabelField("  none");
            foreach (CliJobContext j in jobs)
            {
                EditorGUILayout.LabelField($"  {j.Command} [{j.Phase}]", $"{j.ElapsedMs / 1000.0:0.0} s  {j.Id}");
            }

            EditorGUILayout.Space();
            EditorGUILayout.LabelField("Recent commands", EditorStyles.boldLabel);
            _scroll = EditorGUILayout.BeginScrollView(_scroll);
            for (int i = Bridge.Recent.Count - 1; i >= 0; i--)
            {
                Bridge.RecentCommand r = Bridge.Recent[i];
                EditorGUILayout.LabelField($"{r.Time:HH:mm:ss}  {(r.Ok ? "ok " : "ERR")}  {r.Command}", r.DurationMs + " ms");
                if (!r.Ok && !string.IsNullOrEmpty(r.Error))
                {
                    string firstLine = r.Error.Split('\n')[0];
                    EditorGUILayout.HelpBox(firstLine, MessageType.None);
                }
            }
            EditorGUILayout.EndScrollView();

            using (new EditorGUILayout.HorizontalScope())
            {
                if (GUILayout.Button("Reveal mailbox")) EditorUtility.RevealInFinder(BridgePaths.Root);
                if (GUILayout.Button("Clear mailbox") &&
                    EditorUtility.DisplayDialog("Clear Agent Bridge mailbox",
                        "Abort active jobs and delete pending requests and unread responses?", "Clear", "Cancel"))
                {
                    Bridge.ClearMailbox();
                }
            }
        }

        static int CountFiles(string dir, string pattern)
        {
            try
            {
                return Directory.Exists(dir) ? Directory.GetFiles(dir, pattern).Length : 0;
            }
            catch (Exception)
            {
                return 0;
            }
        }
    }
}
