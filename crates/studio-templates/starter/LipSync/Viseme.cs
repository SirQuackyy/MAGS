using System;

namespace Game.Starter.LipSync
{
    /// <summary>
    /// Preston Blair style mouth shapes, in the same order and with the same names as the
    /// studio's viseme tracks (<c>&lt;lineId&gt;.visemes.json</c>):
    /// rest, aa, e, i, o, u, mbp, fv, l, wq.
    /// </summary>
    public enum Viseme
    {
        Rest = 0,
        AA = 1,
        E = 2,
        I = 3,
        O = 4,
        U = 5,
        MBP = 6,
        FV = 7,
        L = 8,
        WQ = 9,
    }

    public static class Visemes
    {
        public const int Count = 10;

        static readonly string[] s_names = { "rest", "aa", "e", "i", "o", "u", "mbp", "fv", "l", "wq" };

        /// <summary>Track name (<c>"mbp"</c>) → viseme; unknown names → <see cref="Viseme.Rest"/>.</summary>
        public static Viseme Parse(string name)
        {
            if (string.IsNullOrEmpty(name)) return Viseme.Rest;
            string n = name.Trim().ToLowerInvariant();
            if (n == "sil") return Viseme.Rest;
            for (int i = 0; i < s_names.Length; i++)
            {
                if (s_names[i] == n) return (Viseme)i;
            }
            return Viseme.Rest;
        }

        public static string Name(Viseme v)
        {
            int i = (int)v;
            return i >= 0 && i < s_names.Length ? s_names[i] : "rest";
        }

        /// <summary>The track name for each enum value, e.g. for editor drop-downs.</summary>
        public static string[] Names()
        {
            return (string[])s_names.Clone();
        }

        internal static int Index(string name)
        {
            return (int)Parse(name);
        }

        internal static bool Valid(int index)
        {
            return index >= 0 && index < Count;
        }

        /// <summary>Clamped 0..1 helper.</summary>
        internal static float Clamp01(float v)
        {
            return v < 0f ? 0f : (v > 1f ? 1f : v);
        }

        internal static void Clear(float[] weights)
        {
            Array.Clear(weights, 0, weights.Length);
        }
    }
}
