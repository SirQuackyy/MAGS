using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;
using System.Threading;
using System.Threading.Tasks;
using Newtonsoft.Json.Linq;
using UnityEditor;

namespace Studio.AgentBridge
{
    /// <summary>Read an imported Ink story with an isolated runtime and no game callbacks.</summary>
    internal static class InkPreview
    {
        const int MaxCompiledCharacters = 2_000_000;
        const int MaxSessions = 4;
        const int MaxTurns = 300;
        const int MaxLines = 16;
        const int MaxChoices = 48;
        const int MaxText = 2048;
        const int MaxSlices = 80;
        static readonly TimeSpan Expiry = TimeSpan.FromMinutes(15);
        static readonly Dictionary<string, Session> Sessions = new Dictionary<string, Session>(StringComparer.Ordinal);
        static Pending s_pending;

        sealed class Session
        {
            internal string Token, Path, Version;
            internal DateTime Used = DateTime.UtcNow;
            internal object Story;
            internal int Revision, Choices;
            internal bool Continue;
        }

        sealed class Pending
        {
            internal string Job;
            internal Session Session;
            internal CancellationTokenSource Cancel;
            internal Task<JObject> Work;
            internal bool Abandoned;
        }

        [CliCommand("editor_ink_preview", Description = "Read and choose branches in the attached Unity project's imported Ink story.")]
        public static object Run(JObject args)
        {
            string action = (string)args["action"];
            string path = ProjectPaths.NormalizeAssetPath((string)args["path"]);
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".ink", StringComparison.OrdinalIgnoreCase))
                throw new CliException("Choose a project Ink story under Assets.");
            ReapAbandoned();
            if (s_pending != null) throw new CliException("The previous Ink preview is still running.");
            Session session;
            var job = new JObject();
            if (action == "start")
            {
                if (args.Count != 2) throw new CliException("Start the chosen story from its beginning.");
                // Report a missing optional package before allocating a session.
                StoryType();
                session = new Session { Token = Guid.NewGuid().ToString("N"), Path = path, Version = Version(path) };
                Renew(session);
            }
            else
            {
                string token = (string)args["session"];
                if (token == null || !Sessions.TryGetValue(token, out session) || session.Path != path ||
                    DateTime.UtcNow - session.Used >= Expiry)
                    throw new CliException("This Ink preview expired. Start the selected story again.");
                RequireVersion(session);
                if (args["revision"]?.Type != JTokenType.Integer || (long)args["revision"] != session.Revision)
                    throw new CliException("Use a choice from the current Ink preview.");
                if (session.Revision >= MaxTurns)
                    throw new CliException("The preview reached its turn limit. Restart to review another branch.");
                if (action == "choose" && args.Count == 5 && args["index"]?.Type == JTokenType.Integer &&
                    (long)args["index"] >= 0 && (long)args["index"] < session.Choices)
                    job["index"] = (int)args["index"];
                else if (action != "continue" || args.Count != 4 || !session.Continue)
                    throw new CliException("Choose a displayed branch or continue the current dialogue.");
            }
            job["session"] = session.Token;
            job["revision"] = session.Revision;
            return CliAsync.Start<InkPreviewJob>(job);
        }

        static void ReapAbandoned()
        {
            if (s_pending == null || !s_pending.Abandoned || !s_pending.Work.IsCompleted) return;
            _ = s_pending.Work.Exception;
            s_pending.Cancel.Dispose();
            s_pending = null;
        }

        static void Renew(Session session)
        {
            while (Sessions.Count >= MaxSessions)
            {
                Session oldest = null;
                foreach (var candidate in Sessions.Values)
                    if (oldest == null || candidate.Used < oldest.Used) oldest = candidate;
                Sessions.Remove(oldest.Token);
            }
            Sessions.Add(session.Token, session);
        }

        static Type StoryType() => Type.GetType("Ink.Runtime.Story, Ink-Libraries", false)
            ?? throw new CliException("Install Ink Unity Integration 2 through the workspace capability to play this story.");
        static string Version(string path) => AssetDatabase.GetAssetDependencyHash(path).ToString();

        static void RequireVersion(Session session)
        {
            if (Version(session.Path) == session.Version) return;
            Sessions.Remove(session.Token);
            throw new CliException("Unity reimported the story or an include. Start the preview again.");
        }

        static string ReadImportedStory(string path)
        {
            var file = AssetDatabase.LoadMainAssetAtPath(path);
            var type = file ? file.GetType() : null;
            if (type?.FullName != "Ink.UnityIntegration.InkFile" || type.Assembly.GetName().Name != "Ink")
                throw new CliException("Unity has no compiled Ink asset for this file. Let the Unity import finish.");
            if (!(type.GetProperty("storyJson")?.GetValue(file) is string compiled) || compiled.Length == 0)
                throw new CliException("Choose the compiled story root. Includes and stories with compiler errors cannot run on their own.");
            if (compiled.Length > MaxCompiledCharacters)
                throw new CliException("The compiled story exceeds the preview size limit.");
            return compiled;
        }

        public sealed class InkPreviewJob : ICliJob
        {
            public void Tick(CliJobContext job)
            {
                if (job.ResumedAfterReload || !Sessions.TryGetValue((string)job.State["session"], out var session))
                {
                    job.Fail("Unity reloaded. Start the Ink preview again.");
                    return;
                }
                try
                {
                    if (job.Phase != "running")
                    {
                        if (session.Revision != (int)job.State["revision"])
                        {
                            job.Fail("The Ink preview already advanced. Use the current choice or restart.");
                            return;
                        }
                        if (s_pending != null)
                        {
                            job.Fail("Another Ink preview started. Try the current action again.");
                            if (session.Revision == 0) Sessions.Remove(session.Token);
                            return;
                        }
                        RequireVersion(session);
                        var type = StoryType();
                        string compiled = session.Story == null ? ReadImportedStory(session.Path) : null;
                        int? choice = (int?)job.State["index"];
                        var pending = new Pending { Job = job.Id, Session = session, Cancel = new CancellationTokenSource() };
                        var cancel = pending.Cancel.Token;
                        // The worker sees compiled JSON and plain Ink objects only. AssetDatabase stays on the Editor thread.
                        pending.Work = Task.Run(() => ReadPage(session, type, compiled, choice, cancel));
                        s_pending = pending;
                        job.Phase = "running";
                        return;
                    }
                    var active = s_pending;
                    if (active == null || active.Job != job.Id)
                        throw new CliException("The Ink preview expired. Start the story again.");
                    if (!active.Work.IsCompleted) return;
                    var page = active.Work.GetAwaiter().GetResult();
                    RequireVersion(session);
                    session.Used = DateTime.UtcNow;
                    session.Choices = ((JArray)page["choices"]).Count;
                    session.Continue = (bool)page["canContinue"];
                    page["session"] = session.Token;
                    page["revision"] = ++session.Revision;
                    page["path"] = session.Path;
                    active.Cancel.Dispose();
                    s_pending = null;
                    job.Complete(page);
                }
                catch (Exception ex)
                {
                    Abort(job, "failed");
                    if (session.Revision == 0 && s_pending?.Session != session) Sessions.Remove(session.Token);
                    // Ink throws readable interpreter errors, including missing external functions.
                    string message = (ex as TargetInvocationException)?.InnerException?.Message ?? ex.Message;
                    job.Fail(message.Length > MaxText ? message.Substring(0, MaxText) : message);
                }
            }

            public void Abort(CliJobContext job, string reason)
            {
                if (s_pending?.Job != job.Id) return;
                var pending = s_pending;
                Sessions.Remove(pending.Session.Token);
                pending.Abandoned = true;
                pending.Cancel.Cancel();
                ReapAbandoned();
            }
        }

        static JObject ReadPage(Session session, Type type, string compiled, int? choice, CancellationToken cancel)
        {
            cancel.ThrowIfCancellationRequested();
            var story = session.Story ?? Activator.CreateInstance(type, compiled);
            session.Story = story;
            type.GetProperty("allowExternalFunctionFallbacks").SetValue(story, false);
            var advance = type.GetMethod("ContinueAsync", new[] { typeof(float) });
            var done = type.GetProperty("asyncContinueComplete");
            var canContinue = type.GetProperty("canContinue");
            var text = type.GetProperty("currentText");
            var tags = type.GetProperty("currentTags");
            if (choice.HasValue)
                type.GetMethod("ChooseChoiceIndex").Invoke(story, new object[] { choice.Value });
            var lines = new JArray();
            int slices = 0;
            for (int line = 0; line < MaxLines && (bool)canContinue.GetValue(story); ++line)
            {
                do
                {
                    cancel.ThrowIfCancellationRequested();
                    if (++slices > MaxSlices)
                        throw new CliException("Ink did not reach a dialogue boundary within the preview budget.");
                    advance.Invoke(story, new object[] { 4f });
                }
                while (!(bool)done.GetValue(story));
                string value = ((string)text.GetValue(story)).TrimEnd('\r', '\n');
                var labels = new JArray();
                foreach (string tag in (IEnumerable)tags.GetValue(story))
                {
                    if (labels.Count >= 8) throw new CliException("An Ink line exceeded the preview tag limit.");
                    labels.Add(ShortText(tag, 256));
                }
                if (value.Length > 0 || labels.Count > 0)
                    lines.Add(new JObject { ["text"] = ShortText(value), ["tags"] = labels });
            }
            bool more = (bool)canContinue.GetValue(story);
            var choices = new JArray();
            if (!more)
            {
                foreach (object option in (IEnumerable)type.GetProperty("currentChoices").GetValue(story))
                {
                    if (choices.Count >= MaxChoices) throw new CliException("This story presents too many choices for the preview.");
                    string label = (string)option.GetType().GetProperty("text")?.GetValue(option)
                        ?? (string)option.GetType().GetField("text").GetValue(option);
                    choices.Add(ShortText(label));
                }
            }
            return new JObject { ["lines"] = lines, ["choices"] = choices, ["canContinue"] = more };
        }

        static string ShortText(string text, int maximum = MaxText)
        {
            if (text.Length <= maximum) return text;
            int length = char.IsHighSurrogate(text[maximum - 2]) ? maximum - 2 : maximum - 1;
            return text.Substring(0, length) + "…";
        }
    }
}
