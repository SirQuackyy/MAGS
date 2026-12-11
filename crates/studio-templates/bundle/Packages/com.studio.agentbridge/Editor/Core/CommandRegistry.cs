using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.ExceptionServices;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    public sealed class CommandEntry
    {
        public string Name { get; internal set; }
        public MethodInfo Method { get; internal set; }
        public CliCommandAttribute Attribute { get; internal set; }

        public object Invoke(JObject args)
        {
            try
            {
                return Method.Invoke(null, new object[] { args ?? new JObject() });
            }
            catch (TargetInvocationException e) when (e.InnerException != null)
            {
                ExceptionDispatchInfo.Capture(e.InnerException).Throw();
                throw; // unreachable
            }
        }
    }

    /// <summary>
    /// Discovers every <c>[CliCommand]</c> method in the loaded assemblies via
    /// <see cref="TypeCache"/>, so projects can add their own commands without registration.
    /// </summary>
    public static class CommandRegistry
    {
        static Dictionary<string, CommandEntry> s_map;

        public static IReadOnlyDictionary<string, CommandEntry> All
        {
            get
            {
                Build();
                return s_map;
            }
        }

        public static CommandEntry Find(string name)
        {
            Build();
            if (string.IsNullOrEmpty(name)) return null;
            return s_map.TryGetValue(name, out CommandEntry e) ? e : null;
        }

        static void Build()
        {
            if (s_map != null) return;
            var map = new Dictionary<string, CommandEntry>(StringComparer.Ordinal);
            foreach (MethodInfo m in TypeCache.GetMethodsWithAttribute<CliCommandAttribute>())
            {
                var attr = m.GetCustomAttribute<CliCommandAttribute>();
                if (attr == null || string.IsNullOrEmpty(attr.Name)) continue;
                ParameterInfo[] ps = m.GetParameters();
                if (!m.IsStatic || ps.Length != 1 || ps[0].ParameterType != typeof(JObject) || m.ReturnType == typeof(void))
                {
                    Debug.LogWarning($"[AgentBridge] [CliCommand(\"{attr.Name}\")] on {m.DeclaringType?.FullName}.{m.Name} ignored: " +
                                     "signature must be 'static object Name(JObject args)'.");
                    continue;
                }
                if (map.TryGetValue(attr.Name, out CommandEntry existing))
                {
                    Debug.LogWarning($"[AgentBridge] duplicate command '{attr.Name}' on {m.DeclaringType?.FullName}.{m.Name}; " +
                                     $"keeping {existing.Method.DeclaringType?.FullName}.{existing.Method.Name}.");
                    continue;
                }
                map[attr.Name] = new CommandEntry { Name = attr.Name, Method = m, Attribute = attr };
            }
            s_map = map;
        }
    }
}
