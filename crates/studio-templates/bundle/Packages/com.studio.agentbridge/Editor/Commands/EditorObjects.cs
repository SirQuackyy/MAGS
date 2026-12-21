using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    // All entry points run synchronously in Bridge.OnUpdate. A gesture holds
    // no modified Unity state until its single, revision-checked commit.
    internal static class EditorObjects
    {
        static readonly Dictionary<GameObject,string> transient = new Dictionary<GameObject,string>();
        static readonly Dictionary<string,GameObject> objects = new Dictionary<string,GameObject>();
        static long revision = 1, treeRevision = 1, snapshotRevision;
        static string previous, generation;
        static GameObject target, lastSelection;
        static bool lastProtected;
        static string gesture, previewOwner;
        static long gestureRevision;
        static Scene gestureScene;
        static Transform gestureParent;
        static double expires;
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
        internal static PreviewHandleEdit PendingHandle { get; private set; }
        static ViewportCommand.SnapProbe snapProbe;
        internal static bool SnapCameraCurrent(Camera camera)
        {
            if (snapProbe==null) return true;
            // A disconnected consumer might never request status or cancel.
            // Drop its mesh on the next Scene frame after the lease expires.
            if (!target || EditorApplication.timeSinceStartup>=expires)
            {
                ClearGesture();
                return true;
            }
            return snapProbe.ObserveCamera(camera);
        }
#endif

        static EditorObjects()
        {
            Undo.undoRedoPerformed += () => { revision++; ClearGesture(); };
            Undo.postprocessModifications += changes => { revision++; return changes; };
            // Unity posts hierarchyChanged asynchronously, including after
            // our own prefab commit. Refresh the tree independently. The
            // actual selected object, ancestry, transform and edit history
            // determine the optimistic write precondition in State().
            EditorApplication.hierarchyChanged += () => treeRevision++;
        }

        internal static GameObject PreviewTarget(string proposed,long expected)
        {
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            if (snapProbe!=null) return null;
#endif
            if (Selection.count!=1 || !target || target!=Selection.activeGameObject || gesture==null ||
                proposed!=gesture || gestureRevision!=expected || revision!=expected || EditorApplication.timeSinceStartup>=expires ||
                EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling || EditorApplication.isUpdating)
                return null;
            State();
            return revision==expected ? target : null;
        }
        // Only valid in-flight samples can extend a held drag. A paused
        // pointer, lost session or stale revision still expires normally.
        internal static void RenewPreview(string token,long expected)
        {
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            if (snapProbe!=null) return;
#endif
            if (token==gesture && expected==gestureRevision && expected==revision && target)
                expires=EditorApplication.timeSinceStartup+12;
        }

        internal static bool PreviewOwnedBy(string owner) => owner!=null && owner==previewOwner;
        internal static void ReleasePreview(string owner)
        {
            if (PreviewOwnedBy(owner)) ClearGesture();
        }

        static void ClearGesture()
        {
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            snapProbe=null;
            PendingHandle=null;
#endif
            target=null;
            gesture=null;
            previewOwner=null;
            gestureRevision=0;
            gestureScene=default;
            gestureParent=null;
            expires=0;
        }

        // Tie overlays to the same selection and epoch as the last status.
        // A changed selection is hidden until the next authoritative poll.
        internal static long ProjectionRevision(GameObject go) =>
            generation==Bridge.Epoch && !lastProtected && Selection.count==1 && go && go==lastSelection && go.scene.isLoaded &&
            !EditorApplication.isPlayingOrWillChangePlaymode && PrefabStageUtility.GetCurrentPrefabStage()==null
                ? revision : 0;

        internal static string Id(GameObject go)
        {
            if (!go) return "";
            if (!EditorApplication.isPlaying && !string.IsNullOrEmpty(go.scene.path))
            {
                var id=GlobalObjectId.GetGlobalObjectIdSlow(go);
                if (id.targetObjectId!=0 && id.identifierType!=0) return id.ToString();
            }
            if (!transient.TryGetValue(go,out var key))
                transient[go]=key=Bridge.Epoch+"-"+Guid.NewGuid().ToString("N");
            return key;
        }

        static JArray Vector(Vector3 v) => new JArray(v.x,v.y,v.z);

        // The URP Inspector calls Undo.AddComponent when a selected light or
        // camera has no additional data. Even a read-only click would then
        // change a scene or prefab override and consume an Undo entry.
        internal static GameObject Inspectable(GameObject go)
        {
#if STUDIO_HAS_URP
            if (!EditorApplication.isPlaying && go &&
                UnityEngine.Rendering.GraphicsSettings.currentRenderPipeline is UnityEngine.Rendering.Universal.UniversalRenderPipelineAsset)
            {
                if (go.TryGetComponent<Light>(out _) && !go.TryGetComponent<UnityEngine.Rendering.Universal.UniversalAdditionalLightData>(out _))
                    throw new CliException("Open this Light in Unity first. Its Inspector needs to add URP Light data.");
                if (go.TryGetComponent<Camera>(out _) && !go.TryGetComponent<UnityEngine.Rendering.Universal.UniversalAdditionalCameraData>(out _))
                    throw new CliException("Open this Camera in Unity first. Its Inspector needs to add URP Camera data.");
            }
#endif
            return go;
        }

        internal static JObject SelectionState(GameObject go)
        {
            if (!go || !go.scene.isLoaded) return null;
            var t=go.transform;
            var light=go.GetComponent<Light>();
            return new JObject {
                ["id"]=Id(go), ["name"]=go.name, ["scene"]=go.scene.path,
                ["parent"]=t.parent ? Id(t.parent.gameObject) : "",
                ["position"]=Vector(t.localPosition), ["rotation"]=Vector(t.localEulerAngles),
                ["scale"]=Vector(t.localScale), ["light"]=light ? new JValue(light.intensity) : JValue.CreateNull(),
                ["prefab"]=PrefabUtility.IsPartOfPrefabInstance(go),
                ["overrides"]=PrefabUtility.IsPartOfPrefabInstance(go) &&
                    PrefabUtility.HasPrefabInstanceAnyOverrides(PrefabUtility.GetOutermostPrefabInstanceRoot(go),false),
                ["dirty"]=go.scene.isDirty
            };
        }

        internal static GameObject AnimationRig(string id, long expected) =>
            SavedPreviewObject(id, expected, "Select the same saved rig again and refresh the pose.");

        internal static GameObject SavedPreviewObject(string id, long expected, string message)
        {
            var state = State();
            var go = Selection.activeGameObject;
            if (Selection.count != 1 || !go || lastProtected || revision != expected ||
                (string)state["selection"]?["id"] != id || !GlobalObjectId.TryParse(id, out var stable) ||
                stable.targetObjectId == 0 || GlobalObjectId.GlobalObjectIdentifierToObjectSlow(stable) != go)
                throw new CliException(message);
            return go;
        }

        static JObject State()
        {
            if (generation!=Bridge.Epoch)
            {
                transient.Clear(); objects.Clear(); ClearGesture(); previous=null; generation=Bridge.Epoch;
            }
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            if (snapProbe!=null && (!target || EditorApplication.timeSinceStartup>=expires)) ClearGesture();
#endif
            var group=EditorSelectionGroup.Snapshot();
            var selected=group==null ? SelectionState(Selection.activeGameObject) : null;
            var issue=selected==null || EditorApplication.isPlaying ? "" :
                EditorInspectorEdit.HierarchyIssue(Selection.activeGameObject);
            lastProtected=issue!="";
            if (lastProtected) selected["hierarchyIssue"]=issue;
            var active=SceneManager.GetActiveScene();
            var saveAs=EditorSceneDocuments.SaveAsTarget();
            string key=active.path+"|"+active.isDirty+"|"+(selected ?? group)?.ToString(Newtonsoft.Json.Formatting.None);
            if (Selection.activeGameObject && Selection.activeGameObject.scene.isLoaded)
            {
                var t=Selection.activeGameObject.transform;
                key+="|"+t.localToWorldMatrix.ToString("R");
                // Replacing a Light with one of identical intensity must also
                // invalidate an in-flight scalar gesture.
                if (selected!=null && t.TryGetComponent<Light>(out var light))
                    key+="|"+EditorInspector.Key(light);
            }
            if (key!=previous || lastSelection!=Selection.activeGameObject) { lastSelection=Selection.activeGameObject; previous=key; revision++; }
            var state=new JObject {
                ["epoch"]=Bridge.Epoch, ["revision"]=revision, ["selection"]=selected,
                ["groupSelection"]=1, ["selectionGroup"]=group, ["editGroupLights"]=1, ["editGroupBoolean"]=1, ["editGroupEnabled"]=1, ["compareGroupFields"]=1,
                ["sceneDocuments"]=1, ["sceneSet"]=EditorSceneDocuments.Scope(),
                ["saveAsScope"]=1, ["documentScene"]=saveAs.IsValid() ? saveAs.path : null,
                ["componentInspector"]=1, ["pinnedInspector"]=1, ["animationClipKeys"]=true, ["animationSourceClips"]=1, ["animationSourceClipKeys"]=true, ["animationSourceClipPose"]=true, ["animationPose"]=1, ["assetUsage"]=1, ["assetVerify"]=true, ["assetMoves"]=true, ["assetReceipt"]=2, ["assetRevision"]=EditorAssets.Revision,
                ["assetSpritePivot"]=EditorAssets.SpritePivotAvailable,
                ["assetThumbnails"]=true, ["propertyEditing"]=true, ["objectRename"]=true, ["objectDeleteReview"]=1, ["treeRevision"]=treeRevision, ["moveSnap"]=Vector(EditorSnapSettings.move),
                ["rotationSnap"]=EditorSnapSettings.rotate, ["scaleSnap"]=EditorSnapSettings.scale,
#if UNITY_2022_3_OR_NEWER
                ["hierarchyMove"]=1,
#endif
                ["activeScene"]=active.path, ["dirty"]=active.isDirty,
                ["playing"]=EditorApplication.isPlaying, ["paused"]=EditorApplication.isPaused
            };
            if (selected!=null && !EditorApplication.isPlaying)
                state["hierarchyView"]=EditorHierarchyView.Read(Selection.activeGameObject,(string)state["sceneSet"]);
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            var follow=ViewportCommand.FollowState(selected==null ? null : Selection.activeGameObject,selected==null ? "" : (string)selected["id"]);
            if (follow!=null) state["cameraFollow"]=follow;
            var handles=ViewportCommand.HandleState(selected==null || lastProtected ? null : Selection.activeGameObject,
                selected==null || lastProtected ? "" : (string)selected["id"],revision);
            if (handles!=null)
            {
                state["handleModes"]=handles;
                state["snapEdit"]=1;
                state["snapFreeVertex"]=1;
                state["snapFreeSurface"]=1;
            }
#endif
            return state;
        }

        static void Walk(GameObject go,int depth,JArray rows)
        {
            if (rows.Count>=2048 || depth>64 || (go.hideFlags & HideFlags.HideInHierarchy)!=0) return;
            string id=Id(go);
            if (objects.ContainsKey(id)) throw new CliException("Ambiguous object identity");
            objects[id]=go;
            rows.Add(new JObject { ["name"]=go.name, ["id"]=id, ["depth"]=depth, ["scene"]=go.scene.path,
                ["prefab"]=PrefabUtility.IsPartOfPrefabInstance(go) });
            foreach (Transform child in go.transform) Walk(child.gameObject,depth+1,rows);
        }

        // One-off Editor-generated thumbnails. Only already imported project
        // assets qualify. Never copy staging files into Assets to preview them.
        static JObject Thumbnail(JObject args)
        {
            var path=CliArgs.RequireStr(args,"path");
            if (!path.StartsWith("Assets/",StringComparison.Ordinal) || path.Contains("\\") ||
                path.Contains(":") || path.Split('/').Any(s=>s.Length==0 || s.StartsWith(".")))
                throw new CliException("Only project assets can be previewed");
            var ext=System.IO.Path.GetExtension(path).ToLowerInvariant();
            if (ext!=".mat" && ext!=".prefab" && ext!=".anim" && ext!=".asset" && ext!=".controller")
                throw new CliException("Unsupported preview type");
            var guid=AssetDatabase.AssetPathToGUID(path,AssetPathToGUIDOptions.OnlyExistingAssets);
            if (string.IsNullOrEmpty(guid) || AssetDatabase.GUIDToAssetPath(guid)!=path)
                throw new CliException("Asset missing or moved");
            var full=ProjectPaths.Full(path);
            var current=ProjectPaths.RootForward;
            foreach (var part in path.Split('/'))
            {
                current=System.IO.Path.Combine(current,part);
                if ((System.IO.File.GetAttributes(current)&System.IO.FileAttributes.ReparsePoint)!=0)
                    throw new CliException("Linked files cannot be previewed");
            }
            string hash;
            using (var file=System.IO.File.OpenRead(full))
            using (var hasher=System.Security.Cryptography.SHA256.Create())
            {
                if (file.Length>16*1024*1024) throw new CliException("Use Unity for large assets");
                hash=BitConverter.ToString(hasher.ComputeHash(file)).Replace("-","").ToLowerInvariant();
            }
            if (hash!=(string)args["sha256"]) throw new CliException("Asset changed. Refresh first.");
            var asset=AssetDatabase.LoadMainAssetAtPath(path);
            if (!asset) throw new CliException("No imported asset");
            var response=new JObject {["sha256"]=hash,["guid"]=guid,["type"]=asset.GetType().Name};
            if (asset is GameObject go)
            {
                response["renderers"]=go.GetComponentsInChildren<Renderer>(true).Length;
                response["colliders"]=go.GetComponentsInChildren<Collider>(true).Length;
            }
            if (asset is Material mat)
            {
                if (mat.shader) response["shader"]=mat.shader.name;
                if (!EditorApplication.isCompiling && !EditorApplication.isUpdating && !EditorUtility.IsDirty(mat))
                    response["shaderStatus"]=ShaderCommands.MaterialStatus(mat);
            }
            var image=AssetPreview.GetAssetPreview(asset);
            if (!image) {response["pending"]=true;return response;}
            var dir=ProjectPaths.Full("Library/AgentBridge/thumbs");
            System.IO.Directory.CreateDirectory(dir);
            var name="editor-"+guid+"-"+AssetDatabase.GetAssetDependencyHash(path)+".png";
            var output=System.IO.Path.Combine(dir,name);
            if (!System.IO.File.Exists(output))
                System.IO.File.WriteAllBytes(output,MaterialLibraryCommands.EncodeReadable(image));
            response["image"]=name;
            return response;
        }

        [CliCommand("editor_objects",AllowWhilePlaying=true)]
        public static object Run(JObject args)
        {
            if (Bridge.IsSnapRequest(args))
            {
                string action=(string)args["action"];
                bool begins=args["snapProbe"]!=null || args["snapEdit"]!=null;
                bool misplacedFree=args["snapFree"]!=null && action!="snapQuery" && action!="snapCommit";
                if (!Bridge.DesktopSnapRequest(args) || (action!="begin" && (begins || misplacedFree)))
                    throw new CliException("Invalid desktop snap request.");
#if !(UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX))
                throw new CliException("Scene snapping requires a supported Scene camera.");
#endif
            }
            if (Application.isBatchMode || (string)args["editorEpoch"]!=Bridge.Epoch ||
                JobStore.ExclusiveJob!=null || EditorApplication.isPlayingOrWillChangePlaymode!=EditorApplication.isPlaying)
                throw new CliException("Editor changed or busy");
            return RunReady(args);
        }

        // Only the command entry point admits requests. The EditMode fixture
        // also exercises this body on the runner's private, unsaved scene.
        static object RunReady(JObject args)
        {
            var op=CliArgs.RequireStr(args,"action");
            bool committing=(op=="commit" || op=="snapCommit") && gesture!=null && gesture==(string)args["gesture"];
            // A concurrent Inspector edit may still be queued for end of frame.
            // Let Unity record it in its original group before reading revision.
            if (committing || op=="hierarchyView" || op=="hierarchyMove") Undo.FlushUndoRecordObjects();
            var state=State();
            if (committing && (!target || gestureRevision!=revision || target.scene!=gestureScene ||
                target.transform.parent!=gestureParent))
            {
                ClearGesture();
                throw new CliException("Stale revision. Refresh selection.");
            }
            if (op=="status")
            {
                if ((bool?)args["componentOverview"]==true && state["selection"] is JObject && Selection.activeGameObject)
                {
                    // Inspector failures must not disconnect the camera or hierarchy.
                    try
                    {
                        var go=Selection.activeGameObject;
                        state["inspectorStamp"]=InspectorCatalog.Stamp(go);
                        state["inspector"]=EditorInspector.Read(go,new JObject());
                    }
                    catch (Exception) { state["inspectorError"]="Unable to inspect this selection. Refresh or open Unity."; }
                }
                return state;
            }
            if (op=="assetUsage" || op=="assetVerify" || op=="assetPivot" || op=="assetLocate" || op=="assetPlan" || op=="assetMove")
            {
                if (target && EditorApplication.timeSinceStartup<expires) throw new CliException("Finish the current gesture.");
                return EditorAssets.Run(op,args);
            }
            if (op=="thumbnail" && !EditorApplication.isPlaying) return Thumbnail(args);
            if (op=="focusGame" && EditorApplication.isPlaying)
            {
                if (!EditorApplication.ExecuteMenuItem("Window/General/Game"))
                    throw new CliException("Open the Game tab in Unity");
                return State();
            }
            if (op=="snapshot")
            {
                foreach (var old in transient.Keys.Where(o=>!o).ToList()) transient.Remove(old);
                objects.Clear();
                snapshotRevision=0;
                var rows=new JArray();
                for (int i=0;i<SceneManager.sceneCount;i++)
                {
                    var scene=SceneManager.GetSceneAt(i);
                    if (scene.isLoaded)
                        foreach (var go in scene.GetRootGameObjects()) Walk(go,0,rows);
                }
                state["rows"]=rows;
                state["limited"]=rows.Count>=2048;
                if (rows.Count<2048) snapshotRevision=treeRevision;
                return state;
            }
            if (op=="cancel" && gesture!=null && (string)args["gesture"]==gesture)
            {
                ClearGesture(); return state;
            }
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            // The followed object can move between status and key-up. Unlock
            // only that exact camera and target, without framing or editing.
            if (op=="frame" && args["follow"]?.Type==JTokenType.Boolean && !(bool)args["follow"])
            {
                var current=Selection.activeGameObject;
                if (!current || Id(current)!=(string)args["id"] || EditorApplication.isPlayingOrWillChangePlaymode ||
                    (target && EditorApplication.timeSinceStartup<expires) || PrefabStageUtility.GetCurrentPrefabStage()!=null)
                    throw new CliException("Selection changed or busy");
                ViewportCommand.Unlock(current,args);
                return State();
            }
#endif
            if ((long?)args["revision"]!=revision) throw new CliException("Stale revision. Refresh selection.");
            if (target && EditorApplication.timeSinceStartup>=expires) ClearGesture();
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            if (op=="snapQuery")
            {
                if (!target || snapProbe==null || PendingHandle==null || gesture==null ||
                    target!=Selection.activeGameObject || (string)args["gesture"]!=gesture)
                    throw new CliException("The Move probe is no longer active.");
                state["snap"]=snapProbe.Query(args,target,revision,treeRevision,PendingHandle,expires);
                return state;
            }
            if (op=="snapCommit")
            {
                if (!committing || !target || target!=Selection.activeGameObject || snapProbe==null ||
                    !snapProbe.Writable || PendingHandle==null)
                    throw new CliException("The snap edit is no longer active.");
                try { snapProbe.Commit(args,target,revision,treeRevision,PendingHandle,expires); }
                finally { ClearGesture(); }
                revision++;
                var updated=State();
                updated["snappedSequence"]=(long)args["sequence"];
                return updated;
            }
            if (snapProbe!=null && op=="commit")
                throw new CliException("This Move probe is read-only. Cancel it to finish.");
#endif
            if (target && op!="commit") throw new CliException("An edit is in progress");
            if (op=="editGroupBoolean")
            {
                var reply=EditorGroupBoolean.Run(args,State,objects,snapshotRevision);
                if ((bool?)reply["applied"]==true) revision++;
                var updated=State();
                updated["groupBooleanResult"]=reply;
                return updated;
            }
            if (op=="editGroupLights")
            {
                var reply=EditorSelectionLights.Run(args,State,objects,snapshotRevision);
                if ((bool?)reply["applied"]==true) revision++;
                var updated=State();
                updated["groupLightResult"]=reply;
                return updated;
            }
            if (op=="selectGroup")
            {
                EditorSelectionGroup.Select(args,state,objects,snapshotRevision);
                return State();
            }
            if (op=="inspectPinned")
            {
                var id=CliArgs.RequireStr(args,"id");
                var scene=CliArgs.RequireStr(args,"scene");
                if (EditorApplication.isPlaying || PrefabStageUtility.GetCurrentPrefabStage()!=null ||
                    snapshotRevision!=treeRevision || (long?)args["treeRevision"]!=treeRevision ||
                    args["page"]?.Type!=JTokenType.Integer ||
                    !objects.TryGetValue(id,out var pinned) || !pinned || !pinned.scene.isLoaded ||
                    EditorSceneManager.IsPreviewScene(pinned.scene) || EditorUtility.IsPersistent(pinned) ||
                    string.IsNullOrEmpty(pinned.scene.path) || scene!=pinned.scene.path || Id(pinned)!=id)
                    throw new CliException("Pinned object changed. Refresh the hierarchy.");
                state["pinnedInspectorResult"]=new JObject {
                    ["id"]=id, ["scene"]=scene, ["name"]=pinned.name,
                    ["data"]=EditorInspector.Read(pinned,new JObject {["page"]=args["page"]})
                };
                return state;
            }
            if (op=="inspect")
            {
                var go=Selection.activeGameObject;
                if (!go || !go.scene.isLoaded || EditorUtility.IsPersistent(go) || (string)args["id"]!=Id(go) ||
                    Selection.count!=1 || Selection.gameObjects.Length!=1 || PrefabStageUtility.GetCurrentPrefabStage()!=null)
                    throw new CliException("Select one loaded scene object on the main stage.");
                string command=CliArgs.RequireStr(args,"op");
                if (command=="catalog")
                {
                    var catalog=InspectorCatalog.Page(go,args);
                    if (catalog["items"].Any(item=>item["uiChild"]!=null || item["urpPair"]!=null || item["audioPair"]!=null || item["particlePair"]!=null))
                    {
                        catalog["treeRevision"]=treeRevision;
                        catalog["sceneSet"]=state["sceneSet"];
                    }
                    state["catalog"]=catalog;
                }
                else if (command=="read") state["inspector"]=EditorInspector.Read(go,args);
                else
                {
                    if (EditorApplication.isPlaying || EditorSceneManager.IsPreviewScene(go.scene) ||
                        ((go.hideFlags|go.transform.hideFlags)&HideFlags.NotEditable)!=0 || PrefabUtility.IsPartOfImmutablePrefab(go))
                        throw new CliException("The selection is read only.");
                    void VerifyStructuralOwner()
                    {
                        if (!go || Selection.count!=1 || Selection.activeGameObject!=go ||
                            go.scene!=SceneManager.GetActiveScene() || (string)args["id"]!=Id(go) ||
                            (string)args["editorEpoch"]!=Bridge.Epoch || !JToken.DeepEquals(args["revision"],State()["revision"]) ||
                            args["treeRevision"]?.Type!=JTokenType.Integer || (long)args["treeRevision"]!=treeRevision ||
                            args["sceneSet"]?.Type!=JTokenType.String || string.IsNullOrEmpty((string)args["sceneSet"]) ||
                            (string)args["sceneSet"]!=EditorSceneDocuments.Scope())
                            throw new CliException("Object or scene changed. Reopen Add Component.");
                    }
                    if (command=="createUiChild")
                    {
                        var child=InspectorCatalog.CreateUiChild(go,args,VerifyStructuralOwner);
                        revision++; treeRevision++;
                        if (!child || Selection.count!=1 || Selection.activeGameObject!=go)
                            throw new CliException("UI child may have been created. Check the hierarchy before continuing.");
                        Selection.activeGameObject=child;
                        state=State();
                        if (!child || !go || Selection.count!=1 || Selection.activeGameObject!=child ||
                            child.transform.parent!=go.transform || !(child.transform is RectTransform))
                            throw new CliException("UI child selection changed. Check Unity before continuing.");
                        state["componentEdited"]=true;
                        state["uiChildCreated"]=new JObject {["parent"]=Id(go),["child"]=Id(child),
                            ["key"]=EditorInspector.Key(child.transform),["type"]=args["type"]};
                        state["inspector"]=EditorInspector.Read(child,new JObject());
                        state["inspectorStamp"]=InspectorCatalog.Stamp(child);
                        // Reopen the requested type as a new read-only search.
                        // It still needs its own review and may have dependencies.
                        if ((string)args["type"]!=typeof(RectTransform).AssemblyQualifiedName)
                            state["catalog"]=InspectorCatalog.Page(child,new JObject {
                                ["query"]=((string)args["type"]).Split(',')[0], ["page"]=0 });
                        return state;
                    }
                    if (command!="add" && command!="addUrp" && command!="addAudioFilter" && command!="addParticles" && command!="remove" && command!="toggle" && command!="set" && command!="setElement" && command!="revert")
                        throw new CliException("Unknown Inspector action.");
                    if (command=="setElement" && (args["revision"]?.Type!=JTokenType.Integer ||
                        args["editorEpoch"]?.Type!=JTokenType.String || (string)args["editorEpoch"]!=Bridge.Epoch ||
                        args["id"]?.Type!=JTokenType.String))
                        throw new CliException("Refresh the collection in the attached Editor.");
                    if (command=="add") InspectorCatalog.CheckType((string)args["type"]);
                    var pair=command=="addParticles" ? InspectorCatalog.AddParticles(go,args,VerifyStructuralOwner)
                        : command=="addUrp" ? InspectorCatalog.AddUrpPair(go,args,VerifyStructuralOwner)
                        : command=="addAudioFilter" ? InspectorCatalog.AddAudioPair(go,args,VerifyStructuralOwner) : null;
                    var addedComponent=pair!=null ? pair[0] : EditorInspectorEdit.ApplyGuarded(go,args,()=>
                    {
                        if (!go || Selection.count!=1 || Selection.activeGameObject!=go ||
                            (string)args["id"]!=Id(go) || (string)args["editorEpoch"]!=Bridge.Epoch ||
                            (long?)args["revision"]!=(long)State()["revision"])
                            throw new CliException("Selection or session changed before the Inspector edit.");
                    });
                    revision++;
                    state=State();
                    state["componentEdited"]=true;
                    // A failed readback cannot turn a committed write into a retry.
                    if (go && go==Selection.activeGameObject)
                    {
                        try
                        {
                            var read=new JObject {["page"]=args["page"] ?? 0};
                            if (command=="toggle" || command=="set" || command=="revert") {
                                read["key"]=args["key"];
                                read["propertyPage"]=args["propertyPage"] ?? 0;
                            }
                            state["inspector"]=command=="addParticles" ? InspectorCatalog.ReadParticles(go,pair,(string)args["type"])
                                : command=="addAudioFilter" ? InspectorCatalog.ReadAudioPair(go,pair)
                                : pair!=null ? InspectorCatalog.ReadUrpPair(go,pair)
                                : command=="setElement" ? EditorInspector.ReadEditedElement(go,args)
                                : command=="add" ? EditorInspector.ReadAdded(go,addedComponent)
                                : EditorInspector.Read(go,read);
                        }
                        catch (Exception) { state["inspectorError"]="Change applied. Refresh to inspect the result."; }
                    }
                }
                if (go && go==Selection.activeGameObject) state["inspectorStamp"]=InspectorCatalog.Stamp(go);
                return state;
            }
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            if (op=="pick" && !EditorApplication.isPlaying && PrefabStageUtility.GetCurrentPrefabStage()==null)
            {
                if ((long?)args["treeRevision"]!=treeRevision) throw new CliException("Refresh hierarchy before picking");
                var hit=Inspectable(ViewportCommand.Pick(args,objects.Values));
                if (Selection.count>1 && hit) Selection.objects=new UnityEngine.Object[]{hit};
                else Selection.activeGameObject=hit;
                return State();
            }
#endif
            if (op=="select")
            {
                var id=CliArgs.RequireStr(args,"id");
                if (!objects.TryGetValue(id,out var go) || !go || !go.scene.isLoaded || Id(go)!=id)
                    throw new CliException("Object changed. Refresh hierarchy.");
                if (args["fromInspector"]!=null) EditorInspector.CheckReference(go,args,treeRevision);
                if (Selection.count>1) Selection.objects=new UnityEngine.Object[]{Inspectable(go)};
                else Selection.activeGameObject=Inspectable(go);
                return State();
            }
            if (EditorApplication.isPlaying || PrefabStageUtility.GetCurrentPrefabStage()!=null)
                throw new CliException("Open the main stage in Edit Mode");
            var selected=Selection.count==1 ? Selection.activeGameObject : null;
            if (op=="undo" || op=="redo")
            {
                if (op=="undo") Undo.PerformUndo(); else Undo.PerformRedo();
                revision++;
                return State();
            }
            if (op=="newScene" || op=="openScene")
            {
                if ((string)args["id"]!=(string)((state["selection"] as JObject)?["id"]))
                    throw new CliException("Selection changed. Refresh before continuing.");
                var outcome=EditorSceneDocuments.Switch(args,()=>revision,()=>treeRevision);
                if (outcome=="created" || outcome=="opened")
                {
                    objects.Clear(); transient.Clear(); previous=null;
                    revision++; treeRevision++;
                }
                var completed=State();
                completed["documentAction"]=op;
                completed["documentOutcome"]=outcome;
                completed["sourceSceneSet"]=args["sceneSet"];
                return completed;
            }
            if (op=="saveAs" && args["saveAsScope"]!=null)
            {
                if ((string)args["id"]!=(string)((state["selection"] as JObject)?["id"]))
                    throw new CliException("Scene changed before Save As");
                var path=EditorSceneDocuments.SaveAs(args,()=>revision,()=>treeRevision,
                    name=>EditorUtility.SaveFilePanelInProject("Save Scene As",name,"unity","Choose a new scene path"));
                objects.Clear(); transient.Clear(); previous=null;
                revision++; treeRevision++;
                var completed=State();
                completed["savedDocument"]=path;
                completed["sourceSceneSet"]=args["sceneSet"];
                return completed;
            }
            if (op=="save" || op=="saveAs")
            {
                var scene=selected && selected.scene.isLoaded ? selected.scene : SceneManager.GetActiveScene();
                string path=scene.path;
                if (op=="saveAs" || string.IsNullOrEmpty(path))
                    path=EditorUtility.SaveFilePanelInProject("Save Scene",scene.name,"unity","Choose a scene path");
                if (string.IsNullOrEmpty(path)) throw new CliException("Save cancelled");
                if (!EditorSceneManager.SaveScene(scene,path)) throw new CliException("Scene save failed");
                revision++;
                return State();
            }
            if (Selection.count!=1 || !selected || Id(selected)!=(string)args["id"] || !selected.scene.isLoaded ||
                (selected.hideFlags & HideFlags.NotEditable)!=0 || (selected.transform.hideFlags & HideFlags.NotEditable)!=0)
                throw new CliException("Selection changed or read-only");
            if ((op=="begin" || op=="commit" || op=="handleMode" || op=="alignToView") &&
                state["selection"]?["hierarchyIssue"]?.Type==JTokenType.String)
                throw new CliException((string)state["selection"]["hierarchyIssue"]);
            if (op=="hierarchyView")
            {
                if (snapshotRevision!=treeRevision || !objects.TryGetValue((string)args["id"],out var listedView) ||
                    listedView!=selected) throw new CliException("Refresh the Hierarchy before changing Scene flags.");
                EditorHierarchyView.Apply(selected,args,state);
                revision++;
                var updated=State();
                updated["hierarchyViewChanged"]=true;
                return updated;
            }
#if UNITY_2022_3_OR_NEWER
            if (op=="hierarchyMove")
            {
                if (snapshotRevision!=treeRevision || !objects.TryGetValue((string)args["id"],out var listedMove) ||
                    listedMove!=selected) throw new CliException("Refresh the Hierarchy before moving an object.");
                var receipt=EditorHierarchyMove.Apply(selected,args,state,objects);
                revision++; treeRevision++;
                var updated=State();
                updated["hierarchyMoveReceipt"]=receipt;
                return updated;
            }
#endif
            if (op=="reviewDelete" || op=="deleteObject")
            {
                if ((string)args["expectedEpoch"]!=Bridge.Epoch || (long?)args["treeRevision"]!=treeRevision ||
                    (string)args["original"]!=selected.name || (string)args["scene"]!=selected.scene.path ||
                    !objects.TryGetValue(Id(selected),out var listed) || listed!=selected)
                    throw new CliException("Hierarchy changed. Review the selection again.");
                if (op=="reviewDelete")
                {
                    state["deleteReview"]=EditorObjectDelete.Review(selected,revision,treeRevision);
                    return state;
                }
                EditorObjectDelete.Confirm(selected,revision,treeRevision,CliArgs.RequireStr(args,"token"));
                revision++; treeRevision++;
                var deleted=State();
                deleted["objectDeleted"]=true;
                return deleted;
            }
            if (op=="rename")
            {
                // A dialog can remain open across selection changes, project reloads
                // and hierarchy rebuilds. Never retarget a rename to a newer selection.
                if ((string)args["expectedEpoch"]!=Bridge.Epoch ||
                    (long?)args["treeRevision"]!=treeRevision ||
                    (string)args["original"]!=selected.name ||
                    (string)args["scene"]!=selected.scene.path ||
                    !objects.TryGetValue(Id(selected),out var shown) || shown!=selected)
                    throw new CliException("Hierarchy changed. Reopen Rename.");
                if (EditorUtility.IsPersistent(selected) || PrefabUtility.IsPartOfImmutablePrefab(selected) ||
                    (selected.hideFlags & (HideFlags.DontSaveInEditor|HideFlags.HideInHierarchy))!=0)
                    throw new CliException("Select an editable scene object.");
                var proposed=args["name"]?.Type==JTokenType.String ? (string)args["name"] : null;
                if (String.IsNullOrWhiteSpace(proposed) || proposed.Length>255 || proposed.Any(Char.IsControl) ||
                    proposed!=proposed.Trim() || proposed==selected.name)
                    throw new CliException("Enter a different single-line name of 1–255 characters.");
                Undo.IncrementCurrentGroup();
                Undo.RecordObject(selected,"MAGS Rename GameObject");
                selected.name=proposed;
                if (PrefabUtility.IsPartOfPrefabInstance(selected))
                    PrefabUtility.RecordPrefabInstancePropertyModifications(selected);
                Undo.FlushUndoRecordObjects();
                Undo.IncrementCurrentGroup();
                EditorSceneManager.MarkSceneDirty(selected.scene);
                revision++; treeRevision++;
                return State();
            }
#if UNITY_6000_5_OR_NEWER
            if (op=="createChild")
            {
                if (PrefabUtility.IsPartOfImmutablePrefab(selected))
                    throw new CliException("Immutable prefab");
                Undo.IncrementCurrentGroup();
                var group=Undo.GetCurrentGroup();
                var child=new GameObject(GameObjectUtility.GetUniqueNameForSibling(selected.transform,"GameObject"));
                if (child.scene!=selected.scene) SceneManager.MoveGameObjectToScene(child,selected.scene);
                child.transform.SetParent(selected.transform,false);
                Undo.RegisterCreatedObjectUndo(child,"MAGS Create Child");
                Selection.activeGameObject=child;
                Undo.FlushUndoRecordObjects();
                Undo.CollapseUndoOperations(group);
                Undo.IncrementCurrentGroup();
                revision++; treeRevision++;
                return State();
            }
            if (op=="duplicate" || op=="paste")
            {
                if (op=="paste")
                {
                    var source=CliArgs.RequireStr(args,"source");
                    if (!objects.TryGetValue(source,out var original) || !original ||
                        original.scene!=selected.scene || !original.scene.isLoaded || Id(original)!=source ||
                        original.transform.parent!=selected.transform.parent ||
                        (original.transform.parent ? Id(original.transform.parent.gameObject) : "")!=(string)args["parent"] ||
                        original.scene.path!=(string)args["scene"] ||
                        (original.hideFlags & HideFlags.NotEditable)!=0 || (original.transform.hideFlags & HideFlags.NotEditable)!=0)
                        throw new CliException("Copy reference changed or target is not a sibling");
                    selected=original;
                }
                if (PrefabUtility.IsPartOfPrefabInstance(selected) &&
                    PrefabUtility.GetOutermostPrefabInstanceRoot(selected)!=selected)
                    throw new CliException("Duplicate the prefab root or open the prefab in Unity");
                Undo.IncrementCurrentGroup();
                var group=Undo.GetCurrentGroup();
                var copy=GameObjectUtility.DuplicateGameObject(selected, true);
                if (!copy) throw new CliException("Unity could not duplicate the selection");
                Selection.activeGameObject=copy;
                Undo.FlushUndoRecordObjects();
                Undo.CollapseUndoOperations(group);
                Undo.IncrementCurrentGroup();
                revision++;
                treeRevision++;
                return State();
            }
#endif
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            if (op=="frame")
            {
                ViewportCommand.Frame(selected,(string)args["owner"],args);
                return State();
            }
            if (op=="alignToView")
            {
                ViewportCommand.AlignToView(selected,revision,args);
                revision++;
                var result=State();
                result["alignedSequence"]=(long)args["sequence"];
                return result;
            }
            if (op=="handleMode")
            {
                var handles=ViewportCommand.RequireHandles(selected,revision,args);
                if (args["enabled"]?.Type!=JTokenType.Boolean ||
                    !handles.Configure(handles.Projection,(string)args["mode"],(bool)args["enabled"],CliArgs.Int(args,"tool",-1)))
                    throw new CliException("The selected object does not support this handle mode.");
                return State();
            }
#endif
            if (op=="begin")
            {
                var token=Guid.NewGuid().ToString("N");
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
                PreviewHandleEdit pending=null;
                if (args["projection"]!=null)
                {
                    var handles=ViewportCommand.RequireHandles(selected,revision,args);
                    pending=handles.Begin(selected,handles.Projection,CliArgs.Int(args,"tool",-1),CliArgs.Int(args,"axis",-1));
                    if (pending==null) throw new CliException("The Scene handle is unavailable. Refresh selection.");
                }
                if (args["snapProbe"]!=null || args["snapEdit"]!=null || args["snapFree"]!=null)
                {
                    snapProbe=ViewportCommand.SnapProbe.Begin(args,selected,revision,treeRevision,pending,token);
                    state[snapProbe.Writable ? "snapEdit" : "snapProbe"]=1;
                    state["snapAfterSequence"]=snapProbe.AfterSequence;
                    if (snapProbe.FreeMode!=0) state["snapFree"]=snapProbe.FreeMode;
                }
                PendingHandle=pending;
#else
                if (args["projection"]!=null) throw new CliException("Scene handles require a camera preview.");
#endif
                target=selected;
                previewOwner=(string)args["owner"];
                gesture=token;
                gestureRevision=revision;
                gestureScene=selected.scene;
                gestureParent=selected.transform.parent;
                expires=EditorApplication.timeSinceStartup+12;
                state["gesture"]=gesture;
                return state;
            }
            if (op!="commit" || target!=selected || gesture==null || (string)args["gesture"]!=gesture)
                throw new CliException("Gesture expired or already consumed");
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            var edit=PendingHandle;
#endif
            ClearGesture();
            var axis=CliArgs.Int(args,"axis",-1);
            var value=CliArgs.Float(args,"value",float.NaN);
            var field=CliArgs.RequireStr(args,"field");
            if (axis<0 || axis>2 || float.IsNaN(value) || float.IsInfinity(value) || Math.Abs(value)>100000 ||
                (field!="rotation" && field!="position" && field!="scale" && field!="light"))
                throw new CliException("Unsupported transform");
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
            if (edit!=null)
            {
                int kind=field=="position" ? 1 : field=="rotation" ? 2 : field=="scale" ? 3 : 0;
                if (!edit.Apply(selected.transform,kind,axis,value,true))
                    throw new CliException("Rejected a mismatched or invalid Scene handle.");
                revision++;
                return State();
            }
#endif
            if (field=="light")
            {
                var light=selected.GetComponent<Light>();
                if (!light || axis!=0 || value<0 || (light.hideFlags & HideFlags.NotEditable)!=0)
                    throw new CliException("Invalid or read-only light");
                Undo.IncrementCurrentGroup();
                Undo.RecordObject(light,"MAGS Light Intensity");
                light.intensity=value;
                if (PrefabUtility.IsPartOfPrefabInstance(light)) PrefabUtility.RecordPrefabInstancePropertyModifications(light);
                Undo.FlushUndoRecordObjects();
                Undo.IncrementCurrentGroup();
                revision++;
                return State();
            }
            var t=selected.transform;
            var v=field=="rotation"?t.localEulerAngles:field=="position"?t.localPosition:t.localScale;
            v[axis]=value;
            Undo.IncrementCurrentGroup();
            Undo.RecordObject(t,"MAGS "+field);
            if (field=="rotation") t.localEulerAngles=v;
            else if (field=="position") t.localPosition=v;
            else t.localScale=v;
            if (PrefabUtility.IsPartOfPrefabInstance(t)) PrefabUtility.RecordPrefabInstancePropertyModifications(t);
            Undo.FlushUndoRecordObjects();
            Undo.IncrementCurrentGroup();
            revision++;
            return State();
        }
    }
}
