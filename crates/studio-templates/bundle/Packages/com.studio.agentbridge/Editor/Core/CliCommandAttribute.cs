using System;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Marks a static method as an Agent Bridge command. Required signature:
    /// <code>public static object MyCommand(Newtonsoft.Json.Linq.JObject args)</code>
    /// Return any JSON-convertible value (a <c>JObject</c> is best) for a synchronous
    /// command, or a <see cref="CliAsync"/> to start an asynchronous job that completes
    /// over later Editor ticks and survives domain reloads.
    /// Throw <see cref="CliException"/> to report a clean error to the caller.
    /// </summary>
    [AttributeUsage(AttributeTargets.Method, AllowMultiple = false, Inherited = false)]
    public sealed class CliCommandAttribute : Attribute
    {
        public CliCommandAttribute(string name)
        {
            Name = name;
        }

        /// <summary>Command name used in the request's <c>command</c> field.</summary>
        public string Name { get; }

        /// <summary>Human readable description (shown in the Agent Bridge window).</summary>
        public string Description { get; set; }

        /// <summary>
        /// When false (default) the request waits in the inbox while the Editor is in, or
        /// transitioning to, play mode, or while an exclusive job is running.
        /// </summary>
        public bool AllowWhilePlaying { get; set; }

        /// <summary>
        /// Exclusive commands (play-mode jobs, builds) never run concurrently with each other.
        /// </summary>
        public bool Exclusive { get; set; }
    }

    /// <summary>An expected, user-facing command failure. Reported without a stack trace.</summary>
    public sealed class CliException : Exception
    {
        public CliException(string message) : base(message)
        {
        }
    }
}
