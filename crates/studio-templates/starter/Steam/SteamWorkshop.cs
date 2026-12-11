#if !(UNITY_STANDALONE_WIN || UNITY_STANDALONE_LINUX || UNITY_STANDALONE_OSX || STEAMWORKS_WIN || STEAMWORKS_LIN_OSX)
#define DISABLESTEAMWORKS
#endif

using System;
using System.Collections.Generic;
using System.IO;
using UnityEngine;
#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
using Steamworks;
#endif

namespace Game.Starter.Steam
{
    /// <summary>What to upload as a Workshop item (a mod folder laid out for <see cref="ModLoader"/>).</summary>
    public sealed class WorkshopUpload
    {
        /// <summary>0 = create a new item; otherwise update this published file id.</summary>
        public ulong ExistingItemId;
        public string Title = "";
        public string Description = "";
        /// <summary>Absolute path of the mod folder (must contain mod.json).</summary>
        public string ContentFolder = "";
        /// <summary>Absolute path of a preview image (optional, &lt; 1 MB jpg/png).</summary>
        public string PreviewImage = "";
        public string ChangeNote = "";
        public bool Public;
        public List<string> Tags = new List<string>();
    }

    public sealed class WorkshopResult
    {
        public bool Ok;
        public ulong ItemId;
        public string Error;
        /// <summary>The uploader must accept the Workshop legal agreement on the item's page first.</summary>
        public bool NeedsLegalAgreement;
    }

    /// <summary>
    /// Steam Workshop (UGC) for mods: upload a mod folder and find the installed folders of the
    /// items the player subscribed to. Needs the real Steamworks backend; with the test backend
    /// uploads fail with a message and no subscribed items are reported.
    /// </summary>
    public static class SteamWorkshop
    {
        public static bool Available => SteamManager.Backend.IsSteam;

        /// <summary>Install folders of subscribed, installed items.</summary>
        public static List<string> InstalledItemFolders()
        {
            var folders = new List<string>();
#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
            if (!Available) return folders;
            uint count = SteamUGC.GetNumSubscribedItems();
            if (count == 0) return folders;
            var ids = new PublishedFileId_t[count];
            count = SteamUGC.GetSubscribedItems(ids, count);
            for (int i = 0; i < count; i++)
            {
                uint state = SteamUGC.GetItemState(ids[i]);
                if ((state & (uint)EItemState.k_EItemStateInstalled) == 0) continue;
                if (SteamUGC.GetItemInstallInfo(ids[i], out ulong _, out string folder, 1024, out uint _) && Directory.Exists(folder)) folders.Add(folder);
            }
#endif
            return folders;
        }

#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
        static CallResult<CreateItemResult_t> createCall;
        static CallResult<SubmitItemUpdateResult_t> submitCall;
        static UGCUpdateHandle_t updateHandle = UGCUpdateHandle_t.Invalid;
#endif

        /// <summary>Progress of the running upload (0..1), or -1 when none.</summary>
        public static float UploadProgress
        {
            get
            {
#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
                if (updateHandle == UGCUpdateHandle_t.Invalid) return -1f;
                SteamUGC.GetItemUpdateProgress(updateHandle, out ulong done, out ulong total);
                return total == 0 ? 0f : (float)done / total;
#else
                return -1f;
#endif
            }
        }

        /// <summary>
        /// Create (or update) a Workshop item from <paramref name="req"/>. Uploading publishes the
        /// mod to Steam — call it only from an explicit "Upload" action in your mod tools.
        /// </summary>
        public static void Upload(WorkshopUpload req, Action<WorkshopResult> done)
        {
            string problem = Validate(req);
            if (problem != null)
            {
                done?.Invoke(new WorkshopResult { Error = problem });
                return;
            }
#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
            if (!Available)
            {
                done?.Invoke(new WorkshopResult { Error = "Workshop uploads need Steam (the test backend is active)" });
                return;
            }
            if (req.ExistingItemId != 0)
            {
                Submit(req, new PublishedFileId_t(req.ExistingItemId), false, done);
                return;
            }
            createCall ??= CallResult<CreateItemResult_t>.Create();
            createCall.Set(SteamUGC.CreateItem(SteamUtils.GetAppID(), EWorkshopFileType.k_EWorkshopFileTypeCommunity), (r, ioFailure) =>
            {
                if (ioFailure || r.m_eResult != EResult.k_EResultOK)
                {
                    done?.Invoke(new WorkshopResult { Error = ioFailure ? "CreateItem: I/O failure" : $"CreateItem: {r.m_eResult}" });
                    return;
                }
                Submit(req, r.m_nPublishedFileId, r.m_bUserNeedsToAcceptWorkshopLegalAgreement, done);
            });
#else
            done?.Invoke(new WorkshopResult { Error = "Workshop needs Steamworks.NET on a desktop platform" });
#endif
        }

        static string Validate(WorkshopUpload req)
        {
            if (req == null) return "no upload request";
            if (string.IsNullOrWhiteSpace(req.Title) || req.Title.Length > 128) return "title must be 1..128 characters";
            if (req.Description != null && req.Description.Length > 8000) return "description is longer than 8000 characters";
            if (string.IsNullOrEmpty(req.ContentFolder) || !Path.IsPathRooted(req.ContentFolder) || !Directory.Exists(req.ContentFolder)) return "content folder must be an existing absolute path";
            if (!File.Exists(Path.Combine(req.ContentFolder, ModLoader.ManifestName))) return $"content folder has no {ModLoader.ManifestName}";
            if (!string.IsNullOrEmpty(req.PreviewImage) && !File.Exists(req.PreviewImage)) return "preview image not found";
            return null;
        }

#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
        static void Submit(WorkshopUpload req, PublishedFileId_t id, bool legal, Action<WorkshopResult> done)
        {
            var appId = SteamUtils.GetAppID();
            updateHandle = SteamUGC.StartItemUpdate(appId, id);
            SteamUGC.SetItemTitle(updateHandle, req.Title);
            SteamUGC.SetItemDescription(updateHandle, req.Description ?? "");
            SteamUGC.SetItemContent(updateHandle, req.ContentFolder);
            if (!string.IsNullOrEmpty(req.PreviewImage)) SteamUGC.SetItemPreview(updateHandle, req.PreviewImage);
            if (req.Tags != null && req.Tags.Count > 0) SteamUGC.SetItemTags(updateHandle, req.Tags);
            SteamUGC.SetItemVisibility(updateHandle, req.Public
                ? ERemoteStoragePublishedFileVisibility.k_ERemoteStoragePublishedFileVisibilityPublic
                : ERemoteStoragePublishedFileVisibility.k_ERemoteStoragePublishedFileVisibilityPrivate);
            submitCall ??= CallResult<SubmitItemUpdateResult_t>.Create();
            submitCall.Set(SteamUGC.SubmitItemUpdate(updateHandle, req.ChangeNote ?? ""), (r, ioFailure) =>
            {
                updateHandle = UGCUpdateHandle_t.Invalid;
                bool ok = !ioFailure && r.m_eResult == EResult.k_EResultOK;
                done?.Invoke(new WorkshopResult
                {
                    Ok = ok,
                    ItemId = id.m_PublishedFileId,
                    Error = ok ? null : ioFailure ? "SubmitItemUpdate: I/O failure" : $"SubmitItemUpdate: {r.m_eResult}",
                    NeedsLegalAgreement = legal || r.m_bUserNeedsToAcceptWorkshopLegalAgreement,
                });
                if (legal || r.m_bUserNeedsToAcceptWorkshopLegalAgreement)
                    Debug.Log($"[Steam] Workshop item {id.m_PublishedFileId} needs the Workshop legal agreement accepted on its page before it becomes visible");
            });
        }
#endif
    }
}
