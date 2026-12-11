using System;
using System.Collections.Generic;
using Newtonsoft.Json.Linq;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Handler for an asynchronous command. Handlers must be stateless: everything that
    /// must survive a domain reload lives in <see cref="CliJobContext.State"/>, which is
    /// persisted to <c>Library/AgentBridge/jobs/&lt;id&gt;.json</c>. A new handler
    /// instance may be created after every reload.
    /// </summary>
    public interface ICliJob
    {
        /// <summary>
        /// Called once per Editor update until the job calls <see cref="CliJobContext.Complete"/>
        /// or <see cref="CliJobContext.Fail"/>. Call <see cref="CliJobContext.Save"/> before
        /// doing anything that can reload the domain (entering play mode, refreshing assets).
        /// </summary>
        void Tick(CliJobContext job);

        /// <summary>Called on timeout, exception, or when the mailbox is cleared. Undo side effects here.</summary>
        void Abort(CliJobContext job, string reason);
    }

    /// <summary>Returned by a <see cref="CliCommandAttribute"/> method to start an asynchronous job.</summary>
    public sealed class CliAsync
    {
        CliAsync(Type handlerType, JObject initialState)
        {
            HandlerType = handlerType;
            InitialState = initialState ?? new JObject();
        }

        public Type HandlerType { get; }
        public JObject InitialState { get; }

        /// <summary>Starts a job handled by <typeparamref name="T"/>. The initial state should set <c>phase</c>.</summary>
        public static CliAsync Start<T>(JObject initialState = null) where T : ICliJob, new()
        {
            var state = initialState ?? new JObject();
            if (state["phase"] == null) state["phase"] = "init";
            return new CliAsync(typeof(T), state);
        }
    }

    /// <summary>Persistent state of one in-flight asynchronous job.</summary>
    public sealed class CliJobContext
    {
        internal const int MaxLogLines = 500;

        internal CliJobContext()
        {
        }

        public string Id { get; internal set; }
        public string Command { get; internal set; }
        public JObject Args { get; internal set; }

        /// <summary>Free-form persisted state. Survives domain reloads once <see cref="Save"/> has been called.</summary>
        public JObject State { get; internal set; }

        /// <summary>True on the first tick after the job was reloaded from disk (domain reload / Editor restart).</summary>
        public bool ResumedAfterReload { get; internal set; }

        public long ElapsedMs => Bridge.UtcNowMs() - StartedUtcMs;
        public long RemainingMs => DeadlineUtcMs - Bridge.UtcNowMs();
        public bool IsDone => Done;

        /// <summary>Convenience accessor for <c>State["phase"]</c>.</summary>
        public string Phase
        {
            get => (string)State["phase"];
            set => State["phase"] = value;
        }

        internal string HandlerTypeName;
        internal string ResponsePath;
        internal bool ExitOnComplete;
        /// <summary>Process that started the job (batch jobs from a dead process must not be resumed).</summary>
        internal int OwnerPid = System.Diagnostics.Process.GetCurrentProcess().Id;
        internal bool Exclusive;
        internal long CreatedUtcMs;
        internal long StartedUtcMs;
        internal long DeadlineUtcMs;
        internal readonly List<string> Logs = new List<string>();
        internal bool Done;
        internal bool Ok;
        internal JToken Result;
        internal string Error;

        public void Complete(object result)
        {
            if (Done) return;
            Done = true;
            Ok = true;
            Result = JsonValue.From(result);
        }

        public void Fail(string error)
        {
            if (Done) return;
            Done = true;
            Ok = false;
            Error = error;
        }

        /// <summary>Persists <see cref="State"/> (and captured logs) to the job file now.</summary>
        public void Save()
        {
            JobStore.Save(this);
        }

        public void Log(string line)
        {
            if (Logs.Count < MaxLogLines) Logs.Add(line);
        }

        internal JObject ToJson()
        {
            var logs = new JArray();
            foreach (string l in Logs) logs.Add(l);
            return new JObject
            {
                ["protocol"] = Bridge.Protocol,
                ["id"] = Id,
                ["command"] = Command,
                ["handler"] = HandlerTypeName,
                ["args"] = Args,
                ["state"] = State,
                ["logs"] = logs,
                ["createdUtcMs"] = CreatedUtcMs,
                ["startedUtcMs"] = StartedUtcMs,
                ["deadlineUtcMs"] = DeadlineUtcMs,
                ["responsePath"] = ResponsePath,
                ["exitOnComplete"] = ExitOnComplete,
                ["exclusive"] = Exclusive,
                ["ownerPid"] = OwnerPid,
            };
        }

        internal static CliJobContext FromJson(JObject o)
        {
            var ctx = new CliJobContext
            {
                Id = (string)o["id"],
                Command = (string)o["command"],
                HandlerTypeName = (string)o["handler"],
                Args = o["args"] as JObject ?? new JObject(),
                State = o["state"] as JObject ?? new JObject(),
                CreatedUtcMs = JUtil.Long(o["createdUtcMs"], 0),
                StartedUtcMs = JUtil.Long(o["startedUtcMs"], 0),
                DeadlineUtcMs = JUtil.Long(o["deadlineUtcMs"], 0),
                ResponsePath = (string)o["responsePath"],
                ExitOnComplete = JUtil.Bool(o["exitOnComplete"], false),
                OwnerPid = (int)JUtil.Long(o["ownerPid"], 0),
                Exclusive = JUtil.Bool(o["exclusive"], false),
            };
            if (string.IsNullOrEmpty(ctx.Id) || string.IsNullOrEmpty(ctx.HandlerTypeName) || string.IsNullOrEmpty(ctx.ResponsePath))
                throw new FormatException("job file is missing id/handler/responsePath");
            if (o["logs"] is JArray logs)
            {
                foreach (JToken l in logs) ctx.Logs.Add((string)l);
            }
            return ctx;
        }
    }
}
