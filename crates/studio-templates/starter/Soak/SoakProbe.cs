using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Profiling;
#if STARTER_INPUT_SYSTEM
using UnityEngine.InputSystem;
using UnityEngine.InputSystem.Controls;
using UnityEngine.InputSystem.LowLevel;
#endif

namespace Game.Starter
{
    /// <summary>
    /// Soak test probe for player builds. Does nothing unless the player is started with
    /// <c>-soak &lt;folder&gt;</c> (GameDev Agent Studio's Soak tab does this for the last build):
    /// <code>
    /// Game.exe -soak D:/Soak/run1 -soakMinutes 120 -soakSampleSec 10 -soakSeed 7 -soakInput random
    /// </code>
    /// Every <c>-soakSampleSec</c> seconds one JSON line goes to <c>&lt;folder&gt;/samples.jsonl</c>
    /// with the same fields as the Editor sampler (memory, GC count, object counts, frame-time
    /// p50/p95/max, errors since the last sample). With <c>-soakInput random</c> and the Input
    /// System installed, seeded random keyboard/gamepad presses keep the game busy. After
    /// <c>-soakMinutes</c> it writes an <c>end</c> event and quits, so a missing <c>end</c> means
    /// the player crashed or hung.
    /// </summary>
    public sealed class SoakProbe : MonoBehaviour
    {
        string m_path;
        float m_sampleEverySec = 10f;
        double m_deadline;
        double m_start;
        double m_nextSample;
        readonly List<float> m_frameMs = new List<float>();
        int m_errors;
        int m_warnings;
        string m_lastError;
        bool m_random;
        System.Random m_rng;
        float m_holdUntil;
        readonly StringBuilder m_sb = new StringBuilder(512);

        static string Arg(string[] args, string name)
        {
            for (int i = 0; i < args.Length - 1; i++)
            {
                if (string.Equals(args[i], name, StringComparison.OrdinalIgnoreCase)) return args[i + 1];
            }
            return null;
        }

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
        static void Boot()
        {
            string[] args = Environment.GetCommandLineArgs();
            string dir = Arg(args, "-soak");
            if (string.IsNullOrEmpty(dir)) return;
            var go = new GameObject("StudioSoakProbe");
            DontDestroyOnLoad(go);
            var probe = go.AddComponent<SoakProbe>();
            probe.Configure(dir, args);
        }

        void Configure(string dir, string[] args)
        {
            Directory.CreateDirectory(dir);
            m_path = Path.Combine(dir, "samples.jsonl");
            double minutes = Parse(Arg(args, "-soakMinutes"), 30, 1, 12 * 60);
            m_sampleEverySec = (float)Parse(Arg(args, "-soakSampleSec"), 10, 1, 300);
            int seed = (int)Parse(Arg(args, "-soakSeed"), 1, int.MinValue, int.MaxValue);
            m_random = string.Equals(Arg(args, "-soakInput"), "random", StringComparison.OrdinalIgnoreCase);
            m_rng = new System.Random(seed);
            m_start = Time.realtimeSinceStartupAsDouble;
            m_deadline = m_start + minutes * 60.0;
            m_nextSample = m_start;
            Application.logMessageReceived += OnLog;
            File.WriteAllText(m_path, "");
            WriteEvent("start", m_random ? "random" : "idle");
        }

        static double Parse(string s, double fallback, double min, double max)
        {
            if (s == null || !double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out double v)) return fallback;
            return Math.Max(min, Math.Min(max, v));
        }

        void OnDestroy()
        {
            Application.logMessageReceived -= OnLog;
        }

        void OnLog(string condition, string stackTrace, LogType type)
        {
            if (type == LogType.Error || type == LogType.Exception || type == LogType.Assert)
            {
                m_errors++;
                m_lastError = condition != null && condition.Length > 300 ? condition.Substring(0, 300) : condition;
            }
            else if (type == LogType.Warning)
            {
                m_warnings++;
            }
        }

        void Update()
        {
            if (m_path == null) return;
            m_frameMs.Add(Time.unscaledDeltaTime * 1000f);
            if (m_frameMs.Count > 200000) m_frameMs.RemoveAt(0);
            if (m_random) DriveInput();
            double now = Time.realtimeSinceStartupAsDouble;
            if (now >= m_nextSample)
            {
                WriteSample(now);
                m_nextSample = now + m_sampleEverySec;
            }
            if (now >= m_deadline)
            {
                WriteSample(now);
                WriteEvent("end", "duration");
                m_path = null;
                Application.Quit();
            }
        }

        void DriveInput()
        {
#if STARTER_INPUT_SYSTEM
            if (Time.unscaledTime < m_holdUntil) return;
            m_holdUntil = Time.unscaledTime + 0.2f + (float)m_rng.NextDouble() * 1.3f;
            Keyboard kb = Keyboard.current;
            if (kb != null)
            {
                KeyControl[] keys = { kb.wKey, kb.aKey, kb.sKey, kb.dKey, kb.spaceKey, kb.leftShiftKey, kb.eKey };
                int a = m_rng.Next(keys.Length), b = m_rng.Next(keys.Length + 3); // 0–2 keys held
                using (StateEvent.From(kb, out InputEventPtr ptr))
                {
                    for (int i = 0; i < keys.Length; i++) keys[i].WriteValueIntoEvent(i == a || i == b ? 1f : 0f, ptr);
                    InputSystem.QueueEvent(ptr);
                }
            }
            Gamepad gp = Gamepad.current;
            if (gp != null)
            {
                using (StateEvent.From(gp, out InputEventPtr ptr))
                {
                    gp.leftStick.WriteValueIntoEvent(new Vector2((float)(m_rng.NextDouble() * 2 - 1), (float)(m_rng.NextDouble() * 2 - 1)), ptr);
                    gp.buttonSouth.WriteValueIntoEvent(m_rng.Next(2) == 0 ? 0f : 1f, ptr);
                    InputSystem.QueueEvent(ptr);
                }
            }
#endif
        }

        static string Num(double v) => v.ToString("0.##", CultureInfo.InvariantCulture);

        static double Mb(long bytes) => bytes / (1024.0 * 1024.0);

        void WriteSample(double now)
        {
            m_frameMs.Sort();
            float P(float q) => m_frameMs.Count == 0 ? 0f : m_frameMs[Math.Min(m_frameMs.Count - 1, (int)Math.Floor(q * (m_frameMs.Count - 1)))];
            int gameObjects = 0;
            foreach (GameObject go in Resources.FindObjectsOfTypeAll<GameObject>())
            {
                if (go.scene.IsValid()) gameObjects++;
            }
            m_sb.Clear();
            m_sb.Append("{\"t\":").Append(Num(now - m_start))
                .Append(",\"utcMs\":").Append(DateTimeOffset.UtcNow.ToUnixTimeMilliseconds())
                .Append(",\"playing\":true,\"frame\":").Append(Time.frameCount)
                .Append(",\"allocatedMB\":").Append(Num(Mb(Profiler.GetTotalAllocatedMemoryLong())))
                .Append(",\"reservedMB\":").Append(Num(Mb(Profiler.GetTotalReservedMemoryLong())))
                .Append(",\"monoUsedMB\":").Append(Num(Mb(Profiler.GetMonoUsedSizeLong())))
                .Append(",\"monoHeapMB\":").Append(Num(Mb(Profiler.GetMonoHeapSizeLong())))
                .Append(",\"gfxMB\":").Append(Num(Mb(Profiler.GetAllocatedMemoryForGraphicsDriver())))
                .Append(",\"gcCount\":").Append(GC.CollectionCount(0))
                .Append(",\"textures\":").Append(Resources.FindObjectsOfTypeAll(typeof(Texture)).Length)
                .Append(",\"meshes\":").Append(Resources.FindObjectsOfTypeAll(typeof(Mesh)).Length)
                .Append(",\"materials\":").Append(Resources.FindObjectsOfTypeAll(typeof(Material)).Length)
                .Append(",\"audioClips\":").Append(Resources.FindObjectsOfTypeAll(typeof(AudioClip)).Length)
                .Append(",\"gameObjects\":").Append(gameObjects)
                .Append(",\"frames\":").Append(m_frameMs.Count)
                .Append(",\"frameMsP50\":").Append(Num(P(0.5f)))
                .Append(",\"frameMsP95\":").Append(Num(P(0.95f)))
                .Append(",\"frameMsMax\":").Append(Num(m_frameMs.Count == 0 ? 0f : m_frameMs[m_frameMs.Count - 1]))
                .Append(",\"errors\":").Append(m_errors)
                .Append(",\"warnings\":").Append(m_warnings)
                .Append(",\"lastError\":").Append(m_lastError == null ? "null" : Quote(m_lastError))
                .Append("}\n");
            File.AppendAllText(m_path, m_sb.ToString());
            m_frameMs.Clear();
            m_errors = m_warnings = 0;
            m_lastError = null;
        }

        void WriteEvent(string ev, string detail)
        {
            if (m_path == null) return;
            File.AppendAllText(m_path, "{\"event\":" + Quote(ev) + ",\"detail\":" + Quote(detail) + ",\"utcMs\":" +
                                       DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() + ",\"t\":" + Num(Time.realtimeSinceStartupAsDouble - m_start) + "}\n");
        }

        static string Quote(string s)
        {
            var sb = new StringBuilder(s.Length + 2);
            sb.Append('"');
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
                        if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("x4"));
                        else sb.Append(c);
                        break;
                }
            }
            return sb.Append('"').ToString();
        }
    }
}
