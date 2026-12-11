using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;
using Newtonsoft.Json.Linq;
using UnityEditor.PackageManager;
using UnityEditor.PackageManager.Requests;

namespace Studio.AgentBridge
{
    internal static class PackageAddCommand
    {
        static readonly Regex PackageName = new Regex(@"^[a-z0-9][a-z0-9._-]*$", RegexOptions.CultureInvariant);
        static readonly Regex VersionPattern = new Regex(@"^[0-9A-Za-z.+-]+$", RegexOptions.CultureInvariant);

        [CliCommand("package_add", Exclusive = true, Description = "Install a package through the Package Manager (survives the resulting domain reload).")]
        public static object Run(JObject args)
        {
            string name = CliArgs.RequireStr(args, "name").Trim();
            string version = CliArgs.Str(args, "version");
            bool isUrl = name.Contains("://") || name.StartsWith("file:", StringComparison.Ordinal) || name.StartsWith("git@", StringComparison.Ordinal);
            if (!isUrl && !PackageName.IsMatch(name))
                throw new CliException("name must be a package name like com.unity.inputsystem (or a git/file URL)");
            if (!string.IsNullOrEmpty(version) && (isUrl || !VersionPattern.IsMatch(version)))
                throw new CliException("version must be a plain version like 1.7.0 and cannot be combined with a URL");
            string identifier = string.IsNullOrEmpty(version) ? name : name + "@" + version;
            return CliAsync.Start<PackageAddJob>(new JObject
            {
                ["phase"] = "init",
                ["identifier"] = identifier,
                ["name"] = name,
            });
        }
    }

    internal sealed class PackageAddJob : ICliJob
    {
        static readonly Dictionary<string, AddRequest> s_add = new Dictionary<string, AddRequest>();
        static readonly Dictionary<string, ListRequest> s_list = new Dictionary<string, ListRequest>();

        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                    job.Phase = "adding";
                    job.Save(); // the install recompiles scripts and reloads the domain
                    s_add[job.Id] = Client.Add((string)job.State["identifier"]);
                    return;

                case "adding":
                {
                    if (!s_add.TryGetValue(job.Id, out AddRequest add))
                    {
                        // The domain reloaded mid-request: confirm by listing installed packages.
                        job.Phase = "verifying";
                        job.Save();
                        return;
                    }
                    if (!add.IsCompleted) return;
                    s_add.Remove(job.Id);
                    if (add.Status == StatusCode.Success && add.Result != null)
                    {
                        job.Complete(Result(add.Result.name, add.Result.version, "installed"));
                    }
                    else
                    {
                        job.Fail("Package Manager: " + (add.Error != null ? add.Error.message : "add failed"));
                    }
                    return;
                }

                case "verifying":
                {
                    if (!s_list.TryGetValue(job.Id, out ListRequest list))
                    {
                        s_list[job.Id] = Client.List(true, false);
                        return;
                    }
                    if (!list.IsCompleted) return;
                    s_list.Remove(job.Id);
                    if (list.Status != StatusCode.Success)
                    {
                        job.Fail("Package Manager list failed: " + (list.Error != null ? list.Error.message : "unknown error"));
                        return;
                    }
                    string name = (string)job.State["name"];
                    string identifier = (string)job.State["identifier"];
                    UnityEditor.PackageManager.PackageInfo info = list.Result.FirstOrDefault(p =>
                        p.name == name || p.packageId == identifier || p.packageId.EndsWith("@" + name, StringComparison.Ordinal));
                    if (info != null) job.Complete(Result(info.name, info.version, "installed"));
                    else job.Fail("package " + identifier + " is not installed after the Package Manager resolved");
                    return;
                }

                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            s_add.Remove(job.Id);
            s_list.Remove(job.Id);
        }

        static JObject Result(string name, string version, string status)
        {
            return new JObject { ["name"] = name, ["version"] = version, ["status"] = status };
        }
    }
}
