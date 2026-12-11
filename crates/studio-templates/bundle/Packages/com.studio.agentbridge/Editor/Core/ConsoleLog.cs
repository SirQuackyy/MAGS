using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Ring buffer (2000 entries) of every Unity log message, filled from
    /// <see cref="Application.logMessageReceivedThreaded"/> and mirrored to
    /// <c>Library/AgentBridge/console.jsonl</c> so it survives domain reloads.
    /// </summary>
    public static class ConsoleLog
    {
        public struct Entry
        {
            public long UtcMs;
            public string Level;
            public string Message;
            public string Stack;
        }

        public const int Capacity = 2000;
        const int MaxMessageChars = 8000;
        const int MaxStackChars = 4000;

        static readonly object s_lock = new object();
        static readonly Entry[] s_ring = new Entry[Capacity];
        static int s_start;
        static int s_count;
        static readonly List<Entry> s_pending = new List<Entry>();
        static int s_fileLines;
        static bool s_initialized;

        internal static void Init()
        {
            if (s_initialized) return;
            s_initialized = true;
            try
            {
                LoadFromDisk();
            }
            catch (Exception)
            {
                // a corrupt console file only loses history
            }
            Application.logMessageReceivedThreaded += OnLog;
        }

        /// <summary>Lower rank = less severe. log=0, warning=1, error/exception/assert=2.</summary>
        public static int Rank(string level)
        {
            switch (level)
            {
                case "warning":
                    return 1;
                case "error":
                case "exception":
                case "assert":
                    return 2;
                default:
                    return 0;
            }
        }

        static string LevelName(LogType type)
        {
            switch (type)
            {
                case LogType.Warning:
                    return "warning";
                case LogType.Error:
                    return "error";
                case LogType.Exception:
                    return "exception";
                case LogType.Assert:
                    return "assert";
                default:
                    return "log";
            }
        }

        static string Truncate(string s, int max)
        {
            if (string.IsNullOrEmpty(s)) return "";
            return s.Length <= max ? s : s.Substring(0, max) + "...";
        }

        // May be called from any thread.
        static void OnLog(string message, string stackTrace, LogType type)
        {
            var e = new Entry
            {
                UtcMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
                Level = LevelName(type),
                Message = Truncate(message, MaxMessageChars),
                Stack = Truncate(stackTrace, MaxStackChars),
            };
            lock (s_lock)
            {
                Push(e);
                if (s_pending.Count < Capacity) s_pending.Add(e);
            }
        }

        static void Push(Entry e)
        {
            if (s_count < Capacity)
            {
                s_ring[(s_start + s_count) % Capacity] = e;
                s_count++;
            }
            else
            {
                s_ring[s_start] = e;
                s_start = (s_start + 1) % Capacity;
            }
        }

        static List<Entry> Snapshot()
        {
            lock (s_lock)
            {
                var list = new List<Entry>(s_count);
                for (int i = 0; i < s_count; i++) list.Add(s_ring[(s_start + i) % Capacity]);
                return list;
            }
        }

        /// <summary>Entries at or after <paramref name="sinceUtcMs"/> with at least <paramref name="minRank"/>, newest <paramref name="limit"/>, oldest first.</summary>
        public static List<Entry> Query(long sinceUtcMs, int minRank, int limit)
        {
            List<Entry> all = Snapshot();
            var matched = new List<Entry>();
            foreach (Entry e in all)
            {
                if (e.UtcMs >= sinceUtcMs && Rank(e.Level) >= minRank) matched.Add(e);
            }
            if (matched.Count > limit) matched.RemoveRange(0, matched.Count - limit);
            return matched;
        }

        static JObject ToJson(Entry e)
        {
            return new JObject
            {
                ["utcMs"] = e.UtcMs,
                ["level"] = e.Level,
                ["message"] = e.Message,
                ["stack"] = e.Stack,
            };
        }

        /// <summary>Appends unflushed entries to console.jsonl (main thread; called from update and before reloads).</summary>
        public static void Flush()
        {
            List<Entry> batch;
            lock (s_lock)
            {
                if (s_pending.Count == 0) return;
                batch = new List<Entry>(s_pending);
                s_pending.Clear();
            }
            var sb = new StringBuilder();
            foreach (Entry e in batch) sb.Append(ToJson(e).ToString(Formatting.None)).Append('\n');
            try
            {
                Directory.CreateDirectory(BridgePaths.Root);
                File.AppendAllText(BridgePaths.ConsoleFile, sb.ToString(), AtomicFile.Utf8NoBom);
                s_fileLines += batch.Count;
                if (s_fileLines > Capacity * 2) Rewrite();
            }
            catch (Exception)
            {
                lock (s_lock)
                {
                    if (s_pending.Count + batch.Count <= Capacity) s_pending.InsertRange(0, batch);
                }
            }
        }

        /// <summary>Rewrites console.jsonl with just the in-memory ring (keeps the file at ≤ 2000 lines).</summary>
        static void Rewrite()
        {
            List<Entry> entries = Snapshot();
            var sb = new StringBuilder();
            foreach (Entry e in entries) sb.Append(ToJson(e).ToString(Formatting.None)).Append('\n');
            if (AtomicFile.TryWrite(BridgePaths.ConsoleFile, sb.ToString(), out _)) s_fileLines = entries.Count;
        }

        static void LoadFromDisk()
        {
            string path = BridgePaths.ConsoleFile;
            if (!File.Exists(path)) return;
            string[] lines = File.ReadAllLines(path, AtomicFile.Utf8NoBom);
            int first = Math.Max(0, lines.Length - Capacity);
            lock (s_lock)
            {
                for (int i = first; i < lines.Length; i++)
                {
                    if (string.IsNullOrWhiteSpace(lines[i])) continue;
                    try
                    {
                        JObject o = JObject.Parse(lines[i]);
                        Push(new Entry
                        {
                            UtcMs = JUtil.Long(o["utcMs"], 0),
                            Level = (string)o["level"] ?? "log",
                            Message = (string)o["message"] ?? "",
                            Stack = (string)o["stack"] ?? "",
                        });
                    }
                    catch (Exception)
                    {
                        // skip a torn line
                    }
                }
            }
            s_fileLines = lines.Length;
            if (lines.Length > Capacity) Rewrite();
        }
    }

    internal static class ConsoleCommand
    {
        [CliCommand("console", AllowWhilePlaying = true, Description = "Recent Unity console messages (persisted across domain reloads).")]
        public static object Run(JObject args)
        {
            long since = JUtil.Long(args["sinceUtcMs"], 0);
            int limit = Math.Max(1, Math.Min(ConsoleLog.Capacity, CliArgs.Int(args, "limit", 200)));
            string minLevel = CliArgs.Str(args, "minLevel", "log");
            if (minLevel != "log" && minLevel != "warning" && minLevel != "error")
                throw new CliException("minLevel must be log, warning or error");

            ConsoleLog.Flush();
            var entries = new JArray();
            foreach (ConsoleLog.Entry e in ConsoleLog.Query(since, ConsoleLog.Rank(minLevel), limit))
            {
                entries.Add(new JObject
                {
                    ["utcMs"] = e.UtcMs,
                    ["level"] = e.Level,
                    ["message"] = e.Message,
                    ["stack"] = e.Stack,
                });
            }
            return new JObject { ["entries"] = entries };
        }
    }
}
