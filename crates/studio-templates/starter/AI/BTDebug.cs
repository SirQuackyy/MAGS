using System.Collections.Generic;
using System.Globalization;
using System.Text;
using UnityEngine;

namespace Game.Starter.AI
{
    /// <summary>
    /// Live debugger tap for MAGS (bridge command <c>ai_debug</c>, called by reflection):
    /// lists running enemies and, for watched ones, keeps the last 120 ticks — running path, the
    /// result of every node ticked and the blackboard. Costs nothing until an agent is watched, and
    /// records only in the Editor and development builds. A watch stops by itself after 30 s without a poll.
    /// </summary>
    public static class BTDebug
    {
        const int RingSize = 120;
        const float IdleStop = 30f;

        sealed class Watch
        {
            public readonly string[] Ring = new string[RingSize];
            public long Count;
            public float LastPoll;
        }

        static readonly List<EnemyBrain> s_brains = new List<EnemyBrain>();
        static readonly Dictionary<string, Watch> s_watch = new Dictionary<string, Watch>();
        static readonly StringBuilder s_sb = new StringBuilder(1024);

        internal static void Register(EnemyBrain b)
        {
            if (!s_brains.Contains(b)) s_brains.Add(b);
        }

        internal static void Unregister(EnemyBrain b)
        {
            s_brains.Remove(b);
            if (b.DebugId != null) s_watch.Remove(b.DebugId);
        }

        internal static void Record(EnemyBrain b)
        {
#if UNITY_EDITOR || DEVELOPMENT_BUILD
            if (s_watch.Count == 0 || b.DebugId == null || !s_watch.TryGetValue(b.DebugId, out Watch w)) return;
            if (Time.realtimeSinceStartup - w.LastPoll > IdleStop)
            {
                s_watch.Remove(b.DebugId);
                return;
            }
            w.Ring[w.Count % RingSize] = Snapshot(b);
            w.Count++;
#endif
        }

        static string Snapshot(EnemyBrain b)
        {
            BTContext ctx = b.Context;
            StringBuilder sb = s_sb;
            sb.Clear();
            sb.Append("{\"frame\":").Append(Time.frameCount).Append(",\"time\":").Append(ctx.Time.ToString("0.###", CultureInfo.InvariantCulture));
            AppendSource(sb, b);
            sb.Append(",\"path\":[");
            BTNode n = b.Root;
            bool first = true;
            int guard = 0;
            while (n != null && n.IsRunning && guard++ < 128)
            {
                if (!first) sb.Append(',');
                sb.Append('"').Append(Escape(n.Id)).Append('"');
                first = false;
                n = n.RunningChild;
            }
            sb.Append("],\"statuses\":{");
            for (int i = 0; i < ctx.TraceCount; i++)
            {
                if (i > 0) sb.Append(',');
                BTNode t = b.Nodes[ctx.TraceNode[i]];
                sb.Append('"').Append(Escape(t.Id)).Append("\":\"").Append(Label(ctx.TraceStatus[i])).Append('"');
            }
            sb.Append("},\"blackboard\":{");
            Blackboard bb = b.Board;
            for (int i = 0; i < bb.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append('"').Append(Escape(bb.NameAt(i))).Append("\":").Append(bb.ValueJson(i));
            }
            sb.Append("}}");
            return sb.ToString();
        }

        static void AppendSource(StringBuilder sb, EnemyBrain b)
        {
            sb.Append(",\"sourcePath\":\"").Append(Escape(b.BuiltSourcePath))
                .Append("\",\"sourceHash\":\"").Append(Escape(b.BuiltSourceHash)).Append('"');
        }

        static string Label(BTStatus s) => s == BTStatus.Success ? "success" : s == BTStatus.Failure ? "failure" : "running";

        /// <summary>{"playing":bool,"agents":[{id,name,tree,position,watching}]}.</summary>
        public static string ListJson()
        {
            var sb = new StringBuilder(256);
            sb.Append("{\"playing\":").Append(Application.isPlaying ? "true" : "false").Append(",\"agents\":[");
            for (int i = 0; i < s_brains.Count; i++)
            {
                EnemyBrain b = s_brains[i];
                if (b == null) continue;
                if (sb[sb.Length - 1] != '[') sb.Append(',');
                Vector3 p = b.transform.position;
                sb.Append("{\"id\":\"").Append(Escape(b.DebugId)).Append("\",\"name\":\"").Append(Escape(b.name))
                    .Append("\",\"tree\":\"").Append(Escape(b.Tree != null ? b.Tree.name : "")).Append("\",\"position\":[")
                    .Append(p.x.ToString("0.##", CultureInfo.InvariantCulture)).Append(',')
                    .Append(p.y.ToString("0.##", CultureInfo.InvariantCulture)).Append(',')
                    .Append(p.z.ToString("0.##", CultureInfo.InvariantCulture)).Append("],\"watching\":")
                    .Append(s_watch.ContainsKey(b.DebugId ?? "") ? "true" : "false");
                AppendSource(sb, b);
                sb.Append('}');
            }
            return sb.Append("]}").ToString();
        }

        /// <summary>Start (or keep) watching an agent; snapshots recorded after <paramref name="since"/>.</summary>
        public static string WatchJson(string agentId, long since)
        {
            EnemyBrain b = null;
            for (int i = 0; i < s_brains.Count; i++)
            {
                if (s_brains[i] != null && s_brains[i].DebugId == agentId) b = s_brains[i];
            }
            var sb = new StringBuilder(4096);
            sb.Append("{\"agent\":\"").Append(Escape(agentId)).Append("\",\"playing\":").Append(Application.isPlaying ? "true" : "false");
            if (b == null) return sb.Append(",\"cursor\":0,\"snapshots\":[],\"error\":\"no running enemy with that id\"}").ToString();
            if (!s_watch.TryGetValue(agentId, out Watch w))
            {
                w = new Watch();
                s_watch[agentId] = w;
            }
            w.LastPoll = Time.realtimeSinceStartup;
            long from = System.Math.Max(System.Math.Max(0, since), w.Count - RingSize);
            sb.Append(",\"cursor\":").Append(w.Count).Append(",\"snapshots\":[");
            for (long i = from; i < w.Count; i++)
            {
                if (i > from) sb.Append(',');
                sb.Append(w.Ring[i % RingSize]);
            }
            return sb.Append("]}").ToString();
        }

        public static void Stop(string agentId)
        {
            if (agentId != null) s_watch.Remove(agentId);
        }

        public static string Escape(string s)
        {
            if (string.IsNullOrEmpty(s)) return "";
            var sb = new StringBuilder(s.Length + 4);
            foreach (char c in s)
            {
                switch (c)
                {
                    case '"': sb.Append("\\\""); break;
                    case '\\': sb.Append("\\\\"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (c < ' ') sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                        else sb.Append(c);
                        break;
                }
            }
            return sb.ToString();
        }
    }
}
