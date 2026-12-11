using System;
using System.Globalization;
using UnityEngine;

namespace Game.Starter.Multiplayer
{
    /// <summary>What a player instance should start as.</summary>
    public enum MultiplayerRole
    {
        None,
        Host,
        Client,
        Server,
    }

    /// <summary>
    /// Command-line options for local multi-instance tests (the studio's "Launch N instances"
    /// passes them; you can type them yourself too):
    /// <c>-mpHost</c> | <c>-mpClient &lt;index&gt;</c> | <c>-mpServer</c>,
    /// <c>-mpAddress &lt;ip&gt;</c> (address a client connects to, default 127.0.0.1),
    /// <c>-mpPort &lt;port&gt;</c> and <c>-mpWindow x,y,width,height</c> (windowed, tiled).
    /// None of them widen what the host listens on: that is only
    /// <see cref="NetworkBootstrap"/>'s "Allow remote connections" setting.
    /// </summary>
    public sealed class MultiplayerArgs
    {
        public MultiplayerRole Role { get; private set; }
        /// <summary>Client index from <c>-mpClient &lt;i&gt;</c> (0 for the host), -1 when not given.</summary>
        public int Index { get; private set; } = -1;
        public string Address { get; private set; }
        public ushort? Port { get; private set; }
        public RectInt? Window { get; private set; }

        public static MultiplayerArgs Parse(string[] args)
        {
            var r = new MultiplayerArgs();
            if (args == null) return r;
            for (int i = 0; i < args.Length; i++)
            {
                string a = args[i];
                string next = i + 1 < args.Length ? args[i + 1] : null;
                if (Is(a, "-mpHost"))
                {
                    r.Role = MultiplayerRole.Host;
                    r.Index = 0;
                }
                else if (Is(a, "-mpServer"))
                {
                    r.Role = MultiplayerRole.Server;
                }
                else if (Is(a, "-mpClient"))
                {
                    r.Role = MultiplayerRole.Client;
                    if (next != null && int.TryParse(next, NumberStyles.Integer, CultureInfo.InvariantCulture, out int idx))
                    {
                        r.Index = idx;
                        i++;
                    }
                }
                else if (Is(a, "-mpAddress") && next != null)
                {
                    r.Address = next.Trim();
                    i++;
                }
                else if (Is(a, "-mpPort") && next != null)
                {
                    if (ushort.TryParse(next, NumberStyles.Integer, CultureInfo.InvariantCulture, out ushort port) && port > 0) r.Port = port;
                    i++;
                }
                else if (Is(a, "-mpWindow") && next != null)
                {
                    r.Window = ParseRect(next);
                    i++;
                }
            }
            return r;
        }

        static bool Is(string arg, string name) => string.Equals(arg, name, StringComparison.OrdinalIgnoreCase);

        static RectInt? ParseRect(string s)
        {
            string[] p = s.Split(',');
            if (p.Length != 4) return null;
            var v = new int[4];
            for (int i = 0; i < 4; i++)
            {
                if (!int.TryParse(p[i].Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out v[i])) return null;
            }
            if (v[2] < 160 || v[3] < 120) return null;
            return new RectInt(v[0], v[1], v[2], v[3]);
        }

        /// <summary>Windowed size and position from <c>-mpWindow</c> (standalone players only).</summary>
        public void ApplyWindow()
        {
#if !UNITY_EDITOR
            if (!Window.HasValue) return;
            RectInt w = Window.Value;
            Screen.SetResolution(w.width, w.height, FullScreenMode.Windowed);
            Screen.MoveMainWindowTo(Screen.mainWindowDisplayInfo, new Vector2Int(w.x, w.y));
#endif
        }
    }
}
