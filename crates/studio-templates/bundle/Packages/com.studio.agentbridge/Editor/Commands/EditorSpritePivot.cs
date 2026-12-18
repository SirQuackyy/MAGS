using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
#if UNITY_6000_5_OR_NEWER && STUDIO_HAS_2D_SPRITE
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using UnityEditor.U2D.Sprites;
using UnityEditor.SceneManagement;
#endif

namespace Studio.AgentBridge
{
    internal static partial class EditorAssets
    {
#if UNITY_6000_5_OR_NEWER && STUDIO_HAS_2D_SPRITE
        internal const bool SpritePivotAvailable=true;
        const string PivotUndoName="MAGS Sprite Pivot";
        static JObject pendingPivot;
        static double pivotExpires;
        static readonly Dictionary<int,PivotUndo> pivotUndo=new Dictionary<int,PivotUndo>();
        static readonly Dictionary<string,PivotRestore> pivotRestores=new Dictionary<string,PivotRestore>();

        sealed class PivotAsset
        {
            public TextureImporter Importer;
            public ISpriteEditorDataProvider Provider;
            public SpriteRect[] Rects;
            public JObject State;
        }

        sealed class PivotUndo
        {
            public JObject Before, After;
        }

        sealed class PivotRestore
        {
            public JObject Previous, Desired;
            public double Deadline;
        }

        static Vector2 PivotValue(JToken value)
        {
            float Part(JToken v)
            {
                if (v?.Type!=JTokenType.Float && v?.Type!=JTokenType.Integer)
                    throw new CliException("Expected a normalized sprite pivot.");
                double x=(double)v;
                if (!(x>=0 && x<=1)) throw new CliException("Sprite pivot is outside the image.");
                return (float)x;
            }
            if (!(value is JArray a) || a.Count!=2)
                throw new CliException("Expected a normalized sprite pivot.");
            return new Vector2(Part(a[0]),Part(a[1]));
        }

        static string SettingsDigest(AssetImporter importer)
        {
            using (var sha=SHA256.Create())
                return Convert.ToBase64String(sha.ComputeHash(Encoding.UTF8.GetBytes(EditorJsonUtility.ToJson(importer))));
        }

        static PivotAsset CheckPivot(string path,bool allowDirty=false)
        {
            CheckParts(path);
            if (!string.Equals(Path.GetExtension(path),".png",StringComparison.OrdinalIgnoreCase))
                throw new CliException("Select an imported single PNG sprite.");
            CheckLocal(path);
            CheckLocal(path+".meta");
            var guid=GuidAt(path);
            var importer=AssetImporter.GetAtPath(path) as TextureImporter;
            if (!importer || importer.textureType!=TextureImporterType.Sprite ||
                importer.spriteImportMode!=SpriteImportMode.Single ||
                importer.textureShape!=TextureImporterShape.Texture2D)
                throw new CliException("Only a single 2D PNG sprite can use this pivot preview.");
            if (!allowDirty && EditorUtility.IsDirty(importer))
                throw new CliException("Review pending importer edits in Unity first.");

            var factory=new SpriteDataProviderFactories();
            factory.Init();
            var provider=factory.GetSpriteEditorDataProviderFromObject(importer);
            if (provider==null) throw new CliException("This sprite importer has no data provider.");
            provider.InitSpriteEditorDataProvider();
            var cap=provider.GetDataProvider<ISpriteFrameEditCapability>();
            if (cap==null || !cap.GetEditCapability().HasCapability(EEditCapability.EditPivot))
                throw new CliException("This sprite importer has locked pivot editing.");
            var rects=provider.GetSpriteRects();
            var loaded=AssetDatabase.LoadAllAssetsAtPath(path).OfType<Sprite>().Take(2).ToArray();
            importer.GetSourceTextureWidthAndHeight(out var width,out var height);
            if (rects.Length!=1 || loaded.Length!=1 || width<=0 || height<=0 ||
                rects[0].rect!=new Rect(0,0,width,height) || !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(loaded[0],out var spriteGuid,out long id) || spriteGuid!=guid)
                throw new CliException("The sprite does not cover the reviewed image.");
            var sprite=loaded[0];
            if (sprite.rect.width<=0 || sprite.rect.height<=0)
                throw new CliException("The imported sprite dimensions are unavailable.");
            var pivot=new Vector2(sprite.pivot.x/sprite.rect.width,sprite.pivot.y/sprite.rect.height);
            return new PivotAsset {
                Importer=importer, Provider=provider, Rects=rects,
                State=new JObject {
                    ["epoch"]=Bridge.Epoch,["assetRevision"]=revision,["path"]=path,["guid"]=guid,["sha256"]=Hash(path),
                    ["metadata"]=Hash(path+".meta"),["settings"]=SettingsDigest(importer),
                    ["sprite"]=id.ToString(System.Globalization.CultureInfo.InvariantCulture),
                    ["rect"]=rects[0].spriteID.ToString(),["width"]=width,["height"]=height,
                    ["pivot"]=new JArray(pivot.x,pivot.y),["draft"]=new JArray(rects[0].pivot.x,rects[0].pivot.y)
                }
            };
        }

        static bool SamePivotIdentity(JObject a,JObject b) =>
            new[]{ "epoch","path","guid","sha256","sprite","rect","width","height" }
                .All(k=>JToken.DeepEquals(a[k],b[k]));

        static bool PivotMatches(JToken actual,Vector2 expected) =>
            (PivotValue(actual)-expected).sqrMagnitude<=1e-10f;

        static JObject SpritePivot(JObject args)
        {
            string path=CliArgs.RequireStr(args,"path"), stage=CliArgs.RequireStr(args,"stage");
            var asset=CheckPivot(path);
            var current=asset.State;
            if (current["guid"]?.ToString()!=(string)args["guid"] ||
                current["sha256"]?.ToString()!=(string)args["sha256"] ||
                current["metadata"]?.ToString()!=(string)args["metadata"])
                throw new CliException("Sprite or importer changed. Refresh the Project preview.");
            var target=PivotValue(args["pivot"]);
            if (stage=="review")
            {
                var review=(JObject)current.DeepClone();
                review.Remove("settings");
                review.Remove("draft");
                review["proposed"]=new JArray(target.x,target.y);
                pendingPivot=null;
                if (PivotMatches(current["pivot"],target)) return review;
                review["token"]=Guid.NewGuid().ToString("N");
                pendingPivot=(JObject)current.DeepClone();
                pendingPivot["token"]=review["token"];
                pendingPivot["proposed"]=review["proposed"].DeepClone();
                pivotExpires=EditorApplication.timeSinceStartup+60;
                return review;
            }

            var plan=pendingPivot;
            if (stage!="apply" || plan==null || (string)args["token"]!=(string)plan["token"])
                throw new CliException("Review the sprite pivot before applying it.");
            pendingPivot=null;
            if (EditorApplication.timeSinceStartup>=pivotExpires ||
                !SamePivotIdentity(plan,current) || !JToken.DeepEquals(plan["metadata"],current["metadata"]) ||
                !JToken.DeepEquals(plan["assetRevision"],current["assetRevision"]) ||
                !JToken.DeepEquals(plan["settings"],current["settings"]) || !PivotMatches(plan["proposed"],target) ||
                !AssetDatabase.IsOpenForEdit(path+".meta"))
                throw new CliException("The pivot review expired or the importer changed.");

            Undo.IncrementCurrentGroup();
            int group=Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName(PivotUndoName);
            Undo.RegisterCompleteObjectUndo(asset.Importer,PivotUndoName);
            asset.Rects[0].pivot=target;
            asset.Rects[0].alignment=SpriteAlignment.Custom;
            asset.Provider.SetSpriteRects(asset.Rects);
            asset.Provider.Apply();
            asset.Importer.SaveAndReimport();
            Undo.FlushUndoRecordObjects();
            Undo.IncrementCurrentGroup();
            var after=CheckPivot(path).State;
            if (!SamePivotIdentity(current,after) || !PivotMatches(after["pivot"],target))
                throw new CliException("Pivot unconfirmed. Inspect the imported sprite in Unity.");
            if (pivotUndo.Count>=64) pivotUndo.Remove(pivotUndo.Keys.Min());
            pivotUndo[group]=new PivotUndo {Before=current,After=after};
            after=(JObject)after.DeepClone();
            after.Remove("settings");
            after.Remove("draft");
            after["applied"]=true;
            return after;
        }

        static void PivotUndoPerformed(in UndoRedoInfo info)
        {
            if (info.undoName!=PivotUndoName || !pivotUndo.TryGetValue(info.undoGroup,out var change))
                return;
            var desired=info.isRedo ? change.After : change.Before;
            var restore=new PivotRestore {
                Previous=info.isRedo ? change.Before : change.After,
                Desired=desired,Deadline=EditorApplication.timeSinceStartup+3
            };
            if (pivotRestores.Count==0) EditorApplication.update+=CompletePivotRestore;
            pivotRestores[(string)desired["path"]]=restore;
        }

        static void CompletePivotRestore()
        {
            var next=pivotRestores.First();
            var restore=next.Value;
            bool unusable=EditorApplication.timeSinceStartup>=restore.Deadline ||
                EditorApplication.isPlayingOrWillChangePlaymode || PrefabStageUtility.GetCurrentPrefabStage()!=null;
            // Native Undo can arrive during an importer preview update. Wait
            // until the Editor settles, then verify once before doing a write.
            if (!unusable && (EditorApplication.isCompiling || EditorApplication.isUpdating)) return;
            pivotRestores.Remove(next.Key);
            if (pivotRestores.Count==0) EditorApplication.update-=CompletePivotRestore;
            if (unusable) return;
            try
            {
                var asset=CheckPivot(next.Key,true);
                var state=asset.State;
                if (!EditorUtility.IsDirty(asset.Importer) || !SamePivotIdentity(restore.Desired,state) ||
                    !JToken.DeepEquals(restore.Previous["metadata"],state["metadata"]) ||
                    !JToken.DeepEquals(restore.Desired["settings"],state["settings"]) ||
                    !PivotMatches(state["draft"],PivotValue(restore.Desired["draft"])) ||
                    !AssetDatabase.IsOpenForEdit(next.Key+".meta"))
                    return;
                asset.Importer.SaveAndReimport();
            }
            catch (Exception)
            {
                Debug.LogWarning("MAGS could not verify the sprite after Undo or Redo. Inspect its import settings.");
            }
        }
#else
        internal const bool SpritePivotAvailable=false;

        static JObject SpritePivot(JObject args) =>
            throw new CliException("Sprite Pivot review requires the supported Unity 2D Sprite editor. Open the asset in Unity.");
#endif
    }
}
