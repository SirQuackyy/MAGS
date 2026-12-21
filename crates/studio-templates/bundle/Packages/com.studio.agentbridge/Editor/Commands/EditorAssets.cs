using System;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using Newtonsoft.Json.Linq;
using Unity.Collections;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Studio.AgentBridge
{
    // Invoked by EditorObjects on the Editor thread. A plan conveys no authority
    // outside its epoch, exact source bytes, importer state and destination.
    internal static partial class EditorAssets
    {
        static long revision = 1;
        static JObject pending;
        static double expires;

        static EditorAssets()
        {
            EditorApplication.projectChanged += () => revision++;
#if UNITY_6000_5_OR_NEWER && STUDIO_HAS_2D_SPRITE
            Undo.undoRedoEvent += PivotUndoPerformed;
#endif
        }
        internal static long Revision => revision;

        static string GuidAt(string path)
        {
            var guid = AssetDatabase.AssetPathToGUID(path, AssetPathToGUIDOptions.OnlyExistingAssets);
            if (string.IsNullOrEmpty(guid) || AssetDatabase.GUIDToAssetPath(guid) != path)
                throw new CliException("Asset moved or still importing. Refresh Project.");
            return guid;
        }

        static void CheckParts(string path)
        {
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || path.Length > 768 ||
                path.Any(c => char.IsControl(c) || "\\:*?\"<>|".Contains(c)) ||
                path.Split('/').Any(p => p.Length == 0 || p.Length > 240 || p.StartsWith(".") ||
                    p.EndsWith(".") || p.Trim() != p))
                throw new CliException("Use a relative path inside Assets with an existing folder.");
        }

        static void CheckLocal(string path)
        {
            string current = ProjectPaths.RootForward;
            foreach (var part in path.Split('/'))
            {
                current = Path.Combine(current, part);
                if ((File.GetAttributes(current) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("Linked paths cannot be moved from MAGS.");
            }
        }

        static string Hash(string path)
        {
            using (var file = File.OpenRead(ProjectPaths.Full(path)))
            using (var sha = SHA256.Create())
            {
                if (file.Length > 16*1024*1024) throw new CliException("Move large assets in Unity.");
                return BitConverter.ToString(sha.ComputeHash(file)).Replace("-", "").ToLowerInvariant();
            }
        }

        static string CleanImporterHash(string path)
        {
            CheckLocal(path+".meta");
            var importer=AssetImporter.GetAtPath(path);
            if (!importer || EditorUtility.IsDirty(importer))
                throw new CliException("Save pending import settings in Unity before moving the asset.");
            return Hash(path+".meta");
        }

        // MoveAsset can run user callbacks. The original plan alone cannot
        // certify the importer Unity retained after the move.
        static string VerifiedMoveImporter(string from,string to,string expected)
        {
            var old=ProjectPaths.Full(from);
            if (File.Exists(old) || Directory.Exists(old) || File.Exists(old+".meta") || Directory.Exists(old+".meta"))
                throw new CliException("Move unconfirmed. Inspect the original asset and its metadata in Unity.");
            CheckLocal(to);
            var actual=CleanImporterHash(to);
            if (actual!=expected)
                throw new CliException("The moved importer changed. Inspect the asset in Unity.");
            return actual;
        }

        static JObject Plan(string source, string dest)
        {
            CheckParts(source);
            CheckParts(dest);
            var ext = Path.GetExtension(source).ToLowerInvariant();
            if (ext != Path.GetExtension(dest).ToLowerInvariant() ||
                !new[]{".prefab",".mat",".anim",".controller",".png",".jpg",".jpeg",".tga",".wav",".ogg",".mp3",".fbx",".glb"}.Contains(ext))
                throw new CliException("Keep the file type. Move unsupported files in Unity.");
            if (string.Equals(source, dest, StringComparison.OrdinalIgnoreCase))
                throw new CliException("Choose a different name or folder.");
            string folder = dest.Substring(0,dest.LastIndexOf('/'));
            CheckLocal(source);
            CheckLocal(source+".meta");
            CheckLocal(folder);
            if (!AssetDatabase.IsValidFolder(folder)) throw new CliException("Choose an existing Unity folder.");
            if (folder != "Assets") CheckLocal(folder+".meta");
            string guid = GuidAt(source);
            var asset = AssetDatabase.LoadMainAssetAtPath(source);
            if (!asset || EditorUtility.IsDirty(asset))
                throw new CliException("Save the source asset in Unity before moving it.");
            if (!AssetDatabase.IsOpenForEdit(source) || !AssetDatabase.IsOpenForEdit(source+".meta"))
                throw new CliException("Check out the source and its metadata in Unity first.");
            var full = ProjectPaths.Full(dest);
            if (File.Exists(full) || Directory.Exists(full) || File.Exists(full+".meta") ||
                Directory.Exists(full+".meta") || !string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(dest, AssetPathToGUIDOptions.OnlyExistingAssets)))
                throw new CliException("That destination is occupied. Choose a different name.");
            if (!string.IsNullOrEmpty(AssetDatabase.ValidateMoveAsset(source, dest)))
                throw new CliException("Unity cannot move the asset to that location.");
            return new JObject {
                ["source"]=source, ["destination"]=dest, ["guid"]=guid,
                ["sha256"]=Hash(source), ["importer"]=CleanImporterHash(source),
                ["dependencies"]=AssetDatabase.GetAssetDependencyHash(source).ToString(),
                ["folder"]=folder=="Assets" ? "Assets" : GuidAt(folder), ["epoch"]=Bridge.Epoch
            };
        }

        // A local Git receipt is independent of the Editor import result. Require
        // the exact approved path, GUID and content before asking Unity to reload it.
        [CliCommand("forge_preflight", Description = "Measure a reviewed asset and its verified siblings in a disposable desktop import.")]
        public static object VerifyScratch(JObject args)
        {
            string token = CliArgs.RequireStr(args, "token");
            string root = ProjectPaths.RootForward;
            if (!Application.isBatchMode || token.Length != 32 || !token.All(Uri.IsHexDigit) ||
                BatchEntry.GetArg("-magsForgeScratch") != token ||
                !Path.GetFileName(root).StartsWith("mags-forge-check-", StringComparison.Ordinal) ||
                Directory.Exists(Path.Combine(root, ".git")) || File.Exists(Path.Combine(root, ".git")))
                throw new CliException("This check needs the disposable Forge Editor.");

            string marker = Path.Combine(root, ".mags-forge-scratch");
            if (!File.Exists(marker) || (File.GetAttributes(marker) & FileAttributes.ReparsePoint) != 0 ||
                new FileInfo(marker).Length != 32 || File.ReadAllText(marker) != token)
                throw new CliException("The scratch import identity changed.");

            string path = CliArgs.RequireStr(args, "path");
            string ext = Path.GetExtension(path);
            if (!new[]{".glb", ".gltf", ".png", ".wav"}.Contains(ext) ||
                path != "Assets/_Project/forge/Candidate" + ext)
                throw new CliException("Only the copied candidate can be checked.");

            var verify = new JObject {
                ["path"]=path, ["sha256"]=CliArgs.RequireStr(args,"sha256"),
                ["guid"]=GuidAt(path), ["metadata"]=Hash(path+".meta")
            };
            var resources = args["resources"] as JObject ?? new JObject();
            if (resources.Count != 0 && ext != ".gltf" && ext != ".glb")
                throw new CliException("Only glTF candidates can use linked resources.");
            CheckScratchResources(path, resources);
            var result = VerifyVariant(verify, scratch: true);
            result["resources"] = CheckScratchResources(path, resources);
            if (resources.Count > 0 && AssetDatabase.LoadMainAssetAtPath(path) is GameObject model)
            {
                var textures = MeasureLinkedTextures(path, model, resources);
                if (textures.HasValues) result["linkedTextures"] = textures;
            }
            var importer = AssetImporter.GetAtPath(path);
            if (!importer) throw new CliException("Unity did not load a candidate importer.");
            var package = UnityEditor.PackageManager.PackageInfo.FindForAssembly(importer.GetType().Assembly);
            result["token"] = token;
            result["unityVersion"] = Application.unityVersion;
            result["importer"] = importer.GetType().FullName;
            result["package"] = package?.name;
            result["packageVersion"] = package?.version;
            if (args["mipPreview"]?.Type == JTokenType.Boolean && (bool)args["mipPreview"])
            {
                if (ext != ".png" || !(AssetDatabase.LoadMainAssetAtPath(path) is Texture2D))
                    throw new CliException("An imported PNG Texture2D is required for the mip preview.");
                return CliAsync.Start<ForgeTextureMipJob>(new JObject { ["receipt"] = result });
            }
            return result;
        }

        internal static Texture2D CheckScratchMipIdentity(JObject args, JObject receipt)
        {
            const string path = "Assets/_Project/forge/Candidate.png";
            if (!Application.isBatchMode || (string)receipt["path"] != path ||
                (string)receipt["token"] != BatchEntry.GetArg("-magsForgeScratch") ||
                (string)receipt["token"] != (string)args["token"] ||
                (string)receipt["sha256"] != (string)args["sha256"])
                throw new CliException("The scratch mip capture no longer matches its request.");
            CheckLocal(path);
            CheckLocal(path + ".meta");
            if (Hash(path) != (string)receipt["sha256"] ||
                Hash(path + ".meta") != (string)receipt["metadata"] ||
                GuidAt(path) != (string)receipt["guid"] ||
                !(AssetDatabase.LoadMainAssetAtPath(path) is Texture2D texture) ||
                texture.width != (int)receipt["width"] || texture.height != (int)receipt["height"] ||
                texture.mipmapCount != (int)receipt["mipLevels"] ||
                texture.graphicsFormat.ToString() != (string)receipt["graphicsFormat"])
                throw new CliException("The imported texture changed while capturing mip levels.");
            return texture;
        }

        static JObject CheckScratchResources(string candidate, JObject resources)
        {
            if (resources.Count > 128)
                throw new CliException("Too many scratch dependencies.");
            string folder = Path.GetDirectoryName(candidate).Replace('\\', '/');
            var hashes = new JObject();
            foreach (var property in resources.Properties())
            {
                string name = property.Name;
                bool meta = name.EndsWith(".meta", StringComparison.Ordinal);
                string asset = meta ? name.Substring(0, name.Length - 5) : name;
                string ext = Path.GetExtension(asset);
                if (name.Length > 255 || name.Any(char.IsControl)
                    || name.IndexOfAny(new[]{'/', '\\', ':', '#', '?', '%'}) >= 0
                    || !new[]{".bin", ".png", ".jpg", ".jpeg"}.Contains(ext)
                    || (meta && resources[asset] == null)
                    || property.Value.Type != JTokenType.String)
                    throw new CliException("Invalid scratch dependency.");
                string path = folder + "/" + name;
                CheckParts(path);
                CheckLocal(path);
                string hash = Hash(path);
                if (hash != (string)property.Value)
                    throw new CliException("A reviewed scratch dependency changed.");
                hashes[name] = hash;
            }
            return hashes;
        }

        static JObject MeasureLinkedTextures(string candidate, GameObject model, JObject resources)
        {
            string folder = Path.GetDirectoryName(candidate).Replace('\\', '/');
            var names = resources.Properties().Select(p => p.Name)
                .Where(name => new[]{".png", ".jpg", ".jpeg"}.Contains(Path.GetExtension(name)));
            var bound = new System.Collections.Generic.HashSet<Texture>();
            foreach (var material in model.GetComponentsInChildren<Renderer>(true)
                .SelectMany(renderer => renderer.sharedMaterials).Where(material => material).Distinct())
            {
                foreach (string property in material.GetTexturePropertyNames())
                {
                    var texture = material.GetTexture(property);
                    if (texture) bound.Add(texture);
                }
            }
            var measured = new JObject();
            foreach (string name in names)
            {
                var asset = AssetDatabase.LoadMainAssetAtPath(folder + "/" + name);
                var info = new JObject { ["bound"] = false };
                if (asset is Texture2D texture)
                {
                    info["type"] = "Texture2D";
                    info["width"] = texture.width;
                    info["height"] = texture.height;
                    info["bound"] = bound.Contains(texture);
                }
                else info["type"] = asset is Cubemap ? "Cubemap" : "Unavailable";
                measured[name] = info;
            }
            return measured;
        }

        static float? ImportedMeshWidth(GameObject model)
        {
            var instances = model.GetComponentsInChildren<MeshFilter>(true)
                .Select(filter => (mesh: filter.sharedMesh, transform: filter.transform))
                .Concat(model.GetComponentsInChildren<SkinnedMeshRenderer>(true)
                    .Select(renderer => (mesh: renderer.sharedMesh, transform: renderer.transform)))
                .Where(instance => instance.mesh && instance.mesh.vertexCount != 0)
                .ToArray();
            // Measure the imported vertices in the authored pose. glTF accessors
            // can declare the same bounds even when the linked positions differ.
            const int vertexLimit = 1_000_000;
            long vertexCount = instances.Sum(instance => (long)instance.mesh.vertexCount);
            if (vertexCount == 0 || vertexCount > vertexLimit) return null;

            float minimum = float.PositiveInfinity;
            float maximum = float.NegativeInfinity;
            foreach (var instance in instances)
            {
                using var data = MeshUtility.AcquireReadOnlyMeshData(instance.mesh);
                using var vertices = new NativeArray<Vector3>(data[0].vertexCount, Allocator.Temp);
                data[0].GetVertices(vertices);
                var matrix = instance.transform.localToWorldMatrix;
                foreach (var vertex in vertices)
                {
                    float x = matrix.MultiplyPoint3x4(vertex).x;
                    if (float.IsNaN(x) || float.IsInfinity(x)) return null;
                    minimum = Mathf.Min(minimum, x);
                    maximum = Mathf.Max(maximum, x);
                }
            }
            float width = maximum - minimum;
            return float.IsInfinity(width) ? null : width;
        }

        static JObject VerifyVariant(JObject args, bool scratch = false)
        {
            string path = CliArgs.RequireStr(args, "path");
            string guid = CliArgs.RequireStr(args, "guid");
            string sha = CliArgs.RequireStr(args, "sha256");
            CheckParts(path);
            var ext = Path.GetExtension(path);
            if (!path.StartsWith("Assets/_Project/", StringComparison.Ordinal) ||
                !path.Contains("/forge/") || (!new[]{".glb", ".png", ".wav"}.Contains(ext)
                    && !(scratch && ext == ".gltf")))
                throw new CliException("Select an imported Forge variant.");
            CheckLocal(path);
            CheckLocal(path + ".meta");
            if (Hash(path) != sha || guid.Length != 32 || !guid.All(Uri.IsHexDigit))
                throw new CliException("The variant changed. Refresh Project.");
            if (args["metadata"]?.Type == JTokenType.String && Hash(path+".meta") != (string)args["metadata"])
                throw new CliException("The import settings changed. Refresh Project.");
            // An unfocused Editor may not have seen this new file. A GUID
            // lookup alone cannot distinguish that from an external move.
            var known = !string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(path, AssetPathToGUIDOptions.OnlyExistingAssets));
            if (known)
            {
                if (GuidAt(path) != guid) throw new CliException("The imported GUID changed.");
            }
            else
            {
                if (!string.IsNullOrEmpty(AssetDatabase.GUIDToAssetPath(guid)) ||
                    Hash(path+".meta") != CliArgs.RequireStr(args, "metadata") ||
                    !File.ReadLines(ProjectPaths.Full(path+".meta")).Take(8).Any(line=>line.TrimEnd()=="guid: "+guid))
                    throw new CliException("The pending Unity identity changed. Refresh Project.");
            }
            var before = known ? AssetDatabase.LoadMainAssetAtPath(path) : null;
            var importer = known ? AssetImporter.GetAtPath(path) : null;
            if ((before && EditorUtility.IsDirty(before)) || (importer && EditorUtility.IsDirty(importer)))
                throw new CliException("Save pending import settings in Unity before checking this variant.");
            if (args["fixSprite"] != null && args["fixSprite"].Type != JTokenType.Null)
            {
                if (ext != ".png" || !(before is Cubemap) || !(importer is TextureImporter texture) ||
                    !AssetDatabase.IsOpenForEdit(path+".meta") || Hash(path+".meta") != (string)args["fixSprite"])
                    throw new CliException("Texture import settings changed. Inspect the variant again.");
                // Only the explicit correction changes settings. Keep the texture bytes intact.
                texture.textureShape = TextureImporterShape.Texture2D;
                texture.textureType = TextureImporterType.Sprite;
                texture.spriteImportMode = SpriteImportMode.Single;
                texture.SaveAndReimport();
            }
            else AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceSynchronousImport | ImportAssetOptions.ForceUpdate);
            CheckLocal(path);
            CheckLocal(path + ".meta");
            if (Hash(path) != sha || GuidAt(path) != guid)
                throw new CliException("The file or importer changed during verification.");
            var asset = AssetDatabase.LoadMainAssetAtPath(path);
            var result = new JObject {
                ["path"]=path, ["guid"]=guid, ["sha256"]=sha, ["epoch"]=Bridge.Epoch,
                ["metadata"]=Hash(path+".meta"),
                ["type"]=asset ? asset.GetType().Name : "Unknown", ["usable"]=false
            };
            if (ext == ".png" && asset is Cubemap)
                result["fixSprite"] = Hash(path + ".meta");
            if (ext == ".png" && asset is Texture2D tex)
            {
                result["width"]=tex.width;
                result["height"]=tex.height;
                result["mipLevels"]=tex.mipmapCount;
                result["graphicsFormat"]=tex.graphicsFormat.ToString();
                long nativeMemory = UnityEngine.Profiling.Profiler.GetRuntimeMemorySizeLong(tex);
                if (nativeMemory > 0)
                    result["nativeMemoryBytes"] = nativeMemory;
                result["usable"]=tex.width>0 && tex.height>0;
            }
            else if (ext == ".wav" && asset is AudioClip clip)
            {
                result["samples"]=clip.samples;
                result["rate"]=clip.frequency;
                result["channels"]=clip.channels;
                result["usable"]=clip.samples>0 && clip.channels>0 && clip.frequency>0;
            }
            else if ((ext == ".glb" || ext == ".gltf") && asset is GameObject model)
            {
                var meshes = model.GetComponentsInChildren<MeshFilter>(true).Select(m=>m.sharedMesh)
                    .Concat(model.GetComponentsInChildren<SkinnedMeshRenderer>(true).Select(m=>m.sharedMesh))
                    .Where(m=>m && m.vertexCount>0).ToArray();
                var unique = meshes.GroupBy(mesh => mesh).ToArray();
                long triangles = 0;
                long instanceTriangles = 0;
                foreach (var group in unique)
                {
                    var mesh = group.Key;
                    long meshTriangles = 0;
                    for (int submesh = 0; submesh < mesh.subMeshCount; submesh++)
                    {
                        if (mesh.GetTopology(submesh) == MeshTopology.Triangles)
                            meshTriangles += mesh.GetIndexCount(submesh) / 3;
                    }
                    triangles += meshTriangles;
                    instanceTriangles += meshTriangles * group.Count();
                }
                result["meshes"]=meshes.Length;
                result["uniqueMeshes"]=unique.Length;
                result["importedVertices"]=unique.Sum(group=>(long)group.Key.vertexCount);
                result["importedTriangles"]=triangles;
                if (scratch)
                {
                    result["importedInstanceTriangles"] = instanceTriangles;
                    if (ImportedMeshWidth(model) is float width)
                        result["widthMetres"] = width;
                }
                result["usable"]=meshes.Length>0;
            }
            return result;
        }

        // Only the desktop may inspect direct import dependencies. Page across
        // Editor updates so that a large project does not monopolize the bridge.
        sealed class UsageScan
        {
            internal string Path, Guid, Hash, Token;
            internal long Revision;
            internal double Expiry;
            internal string[] Paths;
            internal int Next, Checked, Skipped, Count;
            internal readonly JArray Matches = new JArray();
        }
        static UsageScan scan;

        static void ValidateUsage(UsageScan s)
        {
            CheckParts(s.Path);
            CheckLocal(s.Path);
            CheckLocal(s.Path+".meta");
            if (revision != s.Revision || GuidAt(s.Path) != s.Guid || Hash(s.Path) != s.Hash)
                throw new CliException("Asset or project changed. Refresh usage.");
        }

        static JObject AssetUsage(JObject args)
        {
            string token = (string)args["cursor"];
            UsageScan active;
            if (token == null)
            {
                string path = CliArgs.RequireStr(args, "path");
                if (!path.StartsWith("Assets/_Project/",StringComparison.Ordinal) ||
                    !path.Contains("/forge/") || !new[]{".glb",".png",".wav"}.Contains(Path.GetExtension(path)))
                    throw new CliException("Select a previously imported Forge asset.");
                active = new UsageScan {
                    Path=path, Guid=CliArgs.RequireStr(args,"guid"), Hash=CliArgs.RequireStr(args,"sha256"),
                    Revision=revision
                };
                ValidateUsage(active);
                active.Paths=AssetDatabase.GetAllAssetPaths()
                    .Where(p=>p.StartsWith("Assets/",StringComparison.Ordinal) && p!=path)
                    .Take(32001).ToArray();
            }
            else
            {
                active = scan;
                if (active==null || token!=active.Token || EditorApplication.timeSinceStartup>active.Expiry ||
                    active.Revision!=revision || active.Path!=(string)args["path"] ||
                    active.Guid!=(string)args["guid"] || active.Hash!=(string)args["sha256"])
                    throw new CliException("Usage snapshot expired. Refresh usage.");
            }
            // A continuation is one-use, even if inspection fails.
            scan=null;
            int stop=Math.Min(32000,active.Paths.Length);
            var started=System.Diagnostics.Stopwatch.StartNew();
            int end=Math.Min(stop,active.Next+128);
            while (active.Next<end)
            {
                string path=active.Paths[active.Next++];
                try
                {
                    if (!AssetDatabase.IsValidFolder(path))
                    {
                        CheckParts(path);
                        CheckLocal(path);
                        var dependencies=AssetDatabase.GetDependencies(path,false);
                        if (dependencies.Contains(active.Path,StringComparer.Ordinal))
                        {
                            active.Count++;
                            if (active.Matches.Count<128) active.Matches.Add(path);
                        }
                        active.Checked++;
                    }
                }
                catch (Exception e) when (e is CliException || e is IOException ||
                    e is UnauthorizedAccessException || e is ArgumentException)
                {
                    active.Skipped++;
                }
                if (started.ElapsedMilliseconds>=6) break;
            }
            bool done=active.Next>=stop;
            if (done) ValidateUsage(active);
            else
            {
                active.Expiry=EditorApplication.timeSinceStartup+12.0;
                active.Token=Guid.NewGuid().ToString("N");
                scan=active;
            }
            return new JObject {
                ["epoch"]=Bridge.Epoch, ["revision"]=active.Revision, ["path"]=active.Path,
                ["guid"]=active.Guid, ["sha256"]=active.Hash, ["done"]=done,
                ["cursor"]=done ? null : active.Token, ["visited"]=active.Next,
                ["checked"]=active.Checked, ["skipped"]=active.Skipped, ["count"]=active.Count,
                ["limited"]=active.Paths.Length>32000,
                ["files"]=done ? active.Matches : new JArray()
            };
        }

        internal static JObject Run(string op, JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                EditorApplication.isUpdating || PrefabStageUtility.GetCurrentPrefabStage()!=null)
                throw new CliException("Finish the current Unity operation and return to Edit Mode.");
            if (op=="assetVerify") return VerifyVariant(args);
            if (op=="assetPivot") return SpritePivot(args);
            if (op=="assetUsage") return AssetUsage(args);
            if (op=="assetLocate")
            {
                var ids=args["guids"] as JArray;
                if (ids==null || ids.Count>512) throw new CliException("Invalid bookmark list.");
                var found = new JObject();
                foreach (var candidate in ids)
                {
                    string guid=(string)candidate;
                    if (guid==null || guid.Length!=32 || !guid.All(Uri.IsHexDigit))
                        throw new CliException("Invalid asset identity.");
                    var path=AssetDatabase.GUIDToAssetPath(guid);
                    if (!string.IsNullOrEmpty(path) && path.StartsWith("Assets/", StringComparison.Ordinal)
                        && !AssetDatabase.IsValidFolder(path) && AssetDatabase.AssetPathToGUID(path, AssetPathToGUIDOptions.OnlyExistingAssets)==guid)
                        found[guid]=path;
                }
                return new JObject {["paths"]=found,["epoch"]=Bridge.Epoch};
            }
            if (op=="assetPlan")
            {
                pending=null;
                var plan=Plan(CliArgs.RequireStr(args,"source"),CliArgs.RequireStr(args,"destination"));
                if ((string)plan["guid"]!=(string)args["guid"] || (string)plan["sha256"]!=(string)args["sha256"])
                    throw new CliException("Asset changed. Refresh Project before moving.");
                pending=new JObject {["token"]=Guid.NewGuid().ToString("N"),["plan"]=plan};
                expires=EditorApplication.timeSinceStartup+90;
                return pending;
            }
            if (op!="assetMove" || pending==null || (string)args["token"]!=(string)pending["token"])
                throw new CliException("Review the move again.");
            var approved=(JObject)pending["plan"];
            pending=null; // Consume before validation or mutation. Never repeat a lost response.
            string from=(string)approved["source"], to=(string)approved["destination"];
            if (EditorApplication.timeSinceStartup>expires || !JToken.DeepEquals(approved,args["plan"]) ||
                !JToken.DeepEquals(approved,Plan(from,to)))
                throw new CliException("Move details changed. Review the move again.");
            var source=AssetDatabase.LoadMainAssetAtPath(from);
            if (!AssetDatabase.TryGetGUIDAndLocalFileIdentifier(source,out string id,out long fileId) ||
                id!=(string)approved["guid"])
                throw new CliException("Review the imported asset again.");
            // Unity may rewrite the main object's serialized name during a rename.
            // Compare the imported object, never edit or normalize the project file.
            var nativeRename=Path.GetFileNameWithoutExtension(from)!=Path.GetFileNameWithoutExtension(to)
                && new[]{".mat",".anim",".controller",".prefab"}.Contains(Path.GetExtension(from).ToLowerInvariant());
            var before=nativeRename ? Properties(source) : null;
            if (Hash(from)!=(string)approved["sha256"] || CleanImporterHash(from)!=(string)approved["importer"])
                throw new CliException("Source or importer changed.");
            var error=AssetDatabase.MoveAsset(from,to);
            if (!string.IsNullOrEmpty(error)) throw new CliException("Move rejected. Refresh Project and inspect Unity.");
            revision++;
            var moved=AssetDatabase.LoadMainAssetAtPath(to);
            var metadata=VerifiedMoveImporter(from,to,(string)approved["importer"]);
            var digest=Hash(to);
            if (!moved || GuidAt(to)!=id || !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(moved,out string current,out long after) ||
                current!=id || after!=fileId ||
                (digest!=(string)approved["sha256"] && (!nativeRename ||
                    moved.name!=Path.GetFileNameWithoutExtension(to) || !JToken.DeepEquals(before,Properties(moved)))))
                throw new CliException("Move needs verification. Refresh Project and inspect Unity.");
            return new JObject {["guid"]=id, ["path"]=to, ["sha256"]=digest, ["importer"]=metadata, ["epoch"]=Bridge.Epoch};
        }

        static JObject Properties(UnityEngine.Object asset)
        {
            var properties=JObject.Parse(EditorJsonUtility.ToJson(asset));
            // EditorJsonUtility may wrap the fields in the Unity class name.
            // Ignore only the main object's name. Keep nested names intact.
            var body=properties[asset.GetType().Name] as JObject ?? properties;
            if ((string)body["m_Name"]==asset.name) body.Remove("m_Name");
            return properties;
        }
    }
}
