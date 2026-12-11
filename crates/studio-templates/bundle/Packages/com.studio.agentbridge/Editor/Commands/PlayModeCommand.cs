using Newtonsoft.Json.Linq;
using UnityEditor;

namespace Studio.AgentBridge
{
    internal static class PlayModeCommand
    {
        [CliCommand("play_mode", AllowWhilePlaying = true,
            Description = "enter | exit | pause | resume | step | status of Editor play mode.")]
        public static object Run(JObject args)
        {
            string action = CliArgs.RequireStr(args, "action");
            switch (action)
            {
                case "status":
                    return State();
                case "pause":
                    EditorApplication.isPaused = true;
                    return State();
                case "resume":
                    EditorApplication.isPaused = false;
                    return State();
                case "step":
                    EditorApplication.Step();
                    return State();
                case "enter":
                case "exit":
                {
                    CliJobContext busy = JobStore.ExclusiveJob;
                    if (busy != null)
                        throw new CliException($"cannot {action} play mode while the {busy.Command} job {busy.Id} is running");
                    if (action == "enter" && EditorApplication.isPlaying) return State();
                    if (action == "exit" && !EditorApplication.isPlaying) return State();
                    return CliAsync.Start<PlayModeJob>(new JObject { ["phase"] = "init", ["action"] = action });
                }
                default:
                    throw new CliException("action must be enter, exit, pause, resume, step or status");
            }
        }

        internal static JObject State()
        {
            return new JObject
            {
                ["isPlaying"] = EditorApplication.isPlaying,
                ["isPaused"] = EditorApplication.isPaused,
            };
        }
    }

    internal sealed class PlayModeJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                    if ((string)job.State["action"] == "enter")
                    {
                        PlayModeHelper.Enter(job); // phase "entering", saved before the reload
                    }
                    else
                    {
                        PlayModeHelper.Exit(job); // phase "exiting"
                    }
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job, 1)) return;
                    job.Complete(PlayModeCommand.State());
                    return;
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    job.Complete(PlayModeCommand.State());
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
        }
    }
}
