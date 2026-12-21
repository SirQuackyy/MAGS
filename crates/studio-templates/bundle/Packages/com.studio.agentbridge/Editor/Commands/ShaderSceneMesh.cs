using System;
using System.Collections.Generic;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Studio.AgentBridge
{
    // Retain the selected mesh and its world-space transform without creating a
    // copy of the source GameObject or running any of its scene components.
    internal sealed class ShaderSceneMesh
    {
        public Mesh Mesh { get; }
        public Material Current { get; }
        public string Name { get; }
        public string Fingerprint { get; }
        public string Id { get; }
        public string Scene { get; }
        public long Revision { get; }
        readonly List<(Vector3 position, Quaternion rotation, Vector3 scale)> transforms = new();

        internal ShaderSceneMesh(JObject target)
        {
            if (target == null || target["id"]?.Type != JTokenType.String ||
                target["scene"]?.Type != JTokenType.String || target["revision"]?.Type != JTokenType.Integer)
                throw new CliException("Select one saved Scene mesh.");
            Id = (string)target["id"];
            Scene = (string)target["scene"];
            Revision = (long)target["revision"];
            var selected = EditorObjects.SavedPreviewObject(Id, Revision, "Select the same saved mesh again and refresh Materials.");
            if (selected.scene.path != Scene || !selected.activeInHierarchy ||
                !selected.TryGetComponent<MeshFilter>(out var filter) || !filter.sharedMesh ||
                !selected.TryGetComponent<MeshRenderer>(out var renderer) || !renderer.enabled ||
                renderer.forceRenderingOff || renderer.HasPropertyBlock() ||
                renderer.additionalVertexStreams || filter.sharedMesh.subMeshCount != 1)
                throw new CliException("Choose a visible static MeshRenderer with one material slot and no per-instance vertex data or property overrides.");

            Mesh = filter.sharedMesh;
            var materials = renderer.sharedMaterials;
            if (materials.Length != 1 || !materials[0] || renderer.localBounds != Mesh.bounds)
                throw new CliException("This preview requires one assigned material and the asset's default mesh bounds.");
            Current = materials[0];
            Name = selected.name;
            if (!AssetDatabase.TryGetGUIDAndLocalFileIdentifier(Mesh, out string guid, out long localId) || localId == 0)
                throw new CliException("The selected mesh has no saved asset identity.");
            string meshPath = AssetDatabase.GetAssetPath(Mesh);
            var pipeline = GraphicsSettings.currentRenderPipeline;
            string pipelinePath = pipeline ? AssetDatabase.GetAssetPath(pipeline) : "";
            if (pipeline && string.IsNullOrEmpty(pipelinePath))
                throw new CliException("The active render pipeline has no saved asset identity.");

            var chain = new JArray();
            for (var step = selected.transform; step; step = step.parent)
            {
                if (transforms.Count >= 64) throw new CliException("This mesh's transform hierarchy is too deep to preview.");
                var local = (step.localPosition, step.localRotation, step.localScale);
                transforms.Add(local);
                var matrix = Matrix4x4.TRS(local.localPosition, local.localRotation, local.localScale);
                var row = new JArray();
                for (int i = 0; i < 16; i++)
                {
                    if (float.IsNaN(matrix[i]) || float.IsInfinity(matrix[i]))
                        throw new CliException("The selected transform is invalid.");
                    row.Add(matrix[i]);
                }
                chain.Add(row);
            }
            var inputs = new JArray(Id, Scene, guid, localId,
                meshPath.StartsWith("Assets/") || meshPath.StartsWith("Packages/")
                    ? AssetDatabase.GetAssetDependencyHash(meshPath).ToString() : meshPath,
                pipeline ? AssetDatabase.GetAssetDependencyHash(pipelinePath).ToString() : "Built-in",
                QualitySettings.GetQualityLevel(), QualitySettings.activeColorSpace.ToString(),
                SystemInfo.graphicsDeviceType.ToString(), chain);
            Fingerprint = Hash128.Compute(inputs.ToString(Formatting.None)).ToString();
        }

        internal void Place(Transform target, Func<string, GameObject> make)
        {
            Transform parent = null;
            for (int i = transforms.Count - 1; i >= 0; i--)
            {
                Transform node = i == 0 ? target : make("PreviewTransform").transform;
                var local = transforms[i];
                node.SetParent(parent, false);
                node.SetLocalPositionAndRotation(local.position, local.rotation);
                node.localScale = local.scale;
                parent = node;
            }
        }

        internal JObject Receipt(bool current) => new JObject {
            ["id"] = Id, ["scene"] = Scene, ["revision"] = Revision,
            ["fingerprint"] = Fingerprint, ["source"] = current ? "current" : "candidate"
        };
    }
}
