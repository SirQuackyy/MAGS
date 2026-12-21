using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
using UnityEngine.Rendering.Universal;
#endif

namespace Studio.AgentBridge
{
    internal static partial class LightingCommands
    {
        static bool MatchedAvailable()
        {
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
            return GraphicsSettings.currentRenderPipeline is UniversalRenderPipelineAsset;
#else
            return false;
#endif
        }

        // The camera toggle alone does not activate URP's post passes.
        // Inspect this camera's renderer slot without creating renderers,
        // writing a pipeline asset or falling back to the first list item.
        // "assigned" describes configuration, never a measured pixel change.
        static string RendererPostData(Camera camera)
        {
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
            try
            {
                if (!camera || !(GraphicsSettings.currentRenderPipeline is UniversalRenderPipelineAsset asset) ||
                    !camera.TryGetComponent<UniversalAdditionalCameraData>(out var data)) return "unknown";
                using var source = new SerializedObject(data);
                var index = source.FindProperty("m_RendererIndex");
                if (index == null || index.propertyType != SerializedPropertyType.Integer) return "unknown";
                using var pipeline = new SerializedObject(asset);
                return ReadRendererPostData(pipeline, index.intValue);
            }
            catch (Exception)
            {
                // Optional diagnostics must never lose the save/restore receipt.
                return "unknown";
            }
#else
            return "unknown";
#endif
        }

#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
        static string ReadRendererPostData(SerializedObject pipeline, int index)
        {
            var list = pipeline.FindProperty("m_RendererDataList");
            var fallback = pipeline.FindProperty("m_DefaultRendererIndex");
            if (index < -1 || list == null || !list.isArray ||
                fallback == null || fallback.propertyType != SerializedPropertyType.Integer) return "unknown";
            // URP uses the default for -1, a missing renderer or an obsolete slot.
            if (index < 0 || index >= list.arraySize || !list.GetArrayElementAtIndex(index).objectReferenceValue)
                index = fallback.intValue;
            if (index < 0 || index >= list.arraySize ||
                !(list.GetArrayElementAtIndex(index).objectReferenceValue is UniversalRendererData renderer))
                return "unknown";
            using var config = new SerializedObject(renderer);
            var resource = config.FindProperty("postProcessData");
            if (resource == null || resource.propertyType != SerializedPropertyType.ObjectReference) return "unknown";
            if (!resource.objectReferenceValue) return "missing";
            var tile = config.FindProperty("m_TileOnlyMode");
            return tile != null && tile.propertyType == SerializedPropertyType.Boolean && tile.boolValue
                ? "tileOnly" : "assigned";
        }
#endif

        // Keep the real as-applied screenshot intact. Derive a separate
        // exposure-neutral URP view from the same camera, without editing
        // its data, adding components to it, or touching a Volume profile.
        static JObject MatchedFrame(Camera source, string dir, string ticket, string side, string stamp, bool selected)
        {
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
            GameObject go = null;
            try
            {
                var original = source.GetComponent<UniversalAdditionalCameraData>();
                if (!original || original.renderType != CameraRenderType.Base ||
                    (original.cameraStack?.Count ?? 0) != 0 || source.targetTexture ||
                    source.rect != new Rect(0, 0, 1, 1)) return null;
                var sourceRenderer = original.scriptableRenderer;
                bool originalPost = original.renderPostProcessing;
                string rendererPost = RendererPostData(source);
                go = EditorUtility.CreateGameObjectWithHideFlags("MAGS matched lighting", HideFlags.HideAndDontSave);
                go.transform.SetPositionAndRotation(source.transform.position, source.transform.rotation);
                var view = go.AddComponent<Camera>();
                view.enabled = false;
                view.CopyFrom(source);
                view.enabled = false;
                view.targetTexture = null;
                view.scene = source.gameObject.scene;
                // A physical camera or a custom view can differ from its Transform.
                view.worldToCameraMatrix = source.worldToCameraMatrix;
                view.aspect = 960f / 540;
                view.allowHDR = false;
                view.allowMSAA = false;
                view.allowDynamicResolution = false;
                var data = view.GetUniversalAdditionalCameraData();
                data.renderType = CameraRenderType.Base;
                data.renderPostProcessing = false;
                data.volumeLayerMask = 0;
                data.antialiasing = AntialiasingMode.None;
                data.renderShadows = original.renderShadows;
                if (data.scriptableRenderer != sourceRenderer || sourceRenderer == null) return null;
                // Compare the effective capture matrices as well as the
                // original object and pose. A different culling mask, view
                // or shadow policy makes this a different comparison.
                string Projection()
                {
                    var inv = System.Globalization.CultureInfo.InvariantCulture;
                    var key = view.worldToCameraMatrix.ToString("R", inv) + "|" +
                        view.projectionMatrix.ToString("R", inv) + "|" + view.cullingMask + "|" +
                        data.renderShadows + "|" + QualitySettings.GetQualityLevel();
                    using var sha = SHA256.Create();
                    return Hex(sha.ComputeHash(Encoding.UTF8.GetBytes(key)));
                }
                string projection = Projection();
                var bytes = LightingStudy.Capture(view);
                if (bytes == null || bytes.Length == 0 || bytes.Length > 3000000 || !original ||
                    original.renderPostProcessing != originalPost || data.renderPostProcessing ||
                    data.volumeLayerMask.value != 0 || view.allowHDR || projection != Projection() ||
                    !source || CameraStamp(source) != stamp || view.scene != source.gameObject.scene ||
                    RendererPostData(source) != rendererPost)
                    return null;
                string path = Path.Combine(dir, ticket + "-fixed-" + side + ".png");
                using (var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    file.Write(bytes, 0, bytes.Length);
                using var hash = SHA256.Create();
                return new JObject {
                    ["version"] = 1, ["pipeline"] = "URP", ["postProcessing"] = false, ["postExposure"] = 0,
                    ["camera"] = stamp, ["projection"] = projection, ["selected"] = selected,
                    ["view"] = JsonValue.HierarchyPath(source.transform), ["sourcePost"] = originalPost,
                    ["rendererPostData"] = rendererPost, ["sha256"] = Hex(hash.ComputeHash(bytes))
                };
            }
            catch (Exception)
            {
                // An optional visualization must not discard a valid save
                // receipt, nor grant permission to overwrite an existing PNG.
                return null;
            }
            finally { if (go) UnityEngine.Object.DestroyImmediate(go); }
#else
            return null;
#endif
        }
    }
}
