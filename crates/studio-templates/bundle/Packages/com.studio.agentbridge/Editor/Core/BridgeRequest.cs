using System;
using System.Text.RegularExpressions;
using Newtonsoft.Json.Linq;

namespace Studio.AgentBridge
{
    /// <summary>Parsed <c>inbox/&lt;id&gt;.json</c> request (protocol v1).</summary>
    internal sealed class BridgeRequest
    {
        static readonly Regex SafeId = new Regex("^[A-Za-z0-9._-]{1,128}$", RegexOptions.CultureInvariant);

        public string Id;
        public string Command;
        public JObject Args;
        public int TimeoutMs;
        public long CreatedUtcMs;
        public string Role;

        public long DeadlineUtcMs => CreatedUtcMs + TimeoutMs;

        public static bool IsSafeId(string id) => !string.IsNullOrEmpty(id) && SafeId.IsMatch(id) && id != "." && id != "..";

        public static BridgeRequest Parse(string json, string fallbackId, long fallbackCreatedUtcMs)
        {
            JObject o = JObject.Parse(json);

            int protocol = Bridge.Protocol;
            JToken p = o["protocol"];
            if (p != null && p.Type == JTokenType.Integer) protocol = p.ToObject<int>();
            if (protocol > Bridge.Protocol)
                throw new CliException($"unsupported protocol {protocol}; this bridge speaks protocol {Bridge.Protocol}");

            string id = (string)o["id"];
            if (!IsSafeId(id)) id = fallbackId;

            string command = (string)o["command"];
            if (string.IsNullOrEmpty(command)) throw new CliException("request is missing 'command'");

            int timeout = Bridge.DefaultTimeoutMs;
            JToken t = o["timeoutMs"];
            if (t != null && (t.Type == JTokenType.Integer || t.Type == JTokenType.Float))
            {
                double v = t.ToObject<double>();
                if (v > 0) timeout = (int)Math.Min(v, int.MaxValue);
            }

            long created = fallbackCreatedUtcMs;
            JToken c = o["createdUtcMs"];
            if (c != null && c.Type == JTokenType.Integer) created = c.ToObject<long>();

            return new BridgeRequest
            {
                Id = id,
                Command = command,
                Args = o["args"] as JObject ?? new JObject(),
                TimeoutMs = timeout,
                CreatedUtcMs = created,
                Role = (string)o["role"],
            };
        }
    }
}
