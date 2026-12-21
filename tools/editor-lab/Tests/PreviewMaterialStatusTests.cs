using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using NUnit.Framework;
using UnityEditor;
using UnityEngine;

public sealed class PreviewMaterialStatusTests
{
    [SetUp]
    public void RequireDisposableFixture()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs"))
            Assert.Ignore("Use the disposable North Pier Editor fixture.");
    }

    static JObject Describe(Shader shader)
    {
        Assert.IsTrue(shader, "Expected an imported Shader");
        var type = AppDomain.CurrentDomain.GetAssemblies()
            .Select(a => a.GetType("Studio.AgentBridge.ShaderCommands")).Single(t => t != null);
        var mat = new Material(shader);
        try
        {
            return (JObject)type.GetMethod("MaterialStatus", BindingFlags.NonPublic | BindingFlags.Static)
                .Invoke(null, new object[] { mat });
        }
        finally { UnityEngine.Object.DestroyImmediate(mat); }
    }

    [Test]
    public void ImportedShaderReportsItsCurrentPipelineAndCompilerStatus()
    {
        var shader = Shader.Find("Unlit/Color");
        var report = Describe(shader);
        var pipeline = UnityEngine.Rendering.GraphicsSettings.currentRenderPipeline;
        Assert.That((string)report["pipeline"], Is.EqualTo(pipeline ? pipeline.GetType().Name : "Built-in"));
        Assert.That((string)report["graphicsApi"], Is.EqualTo(SystemInfo.graphicsDeviceType.ToString()));
        Assert.That((string)report["name"], Is.EqualTo(shader.name));
        Assert.That((bool)report["supported"], Is.EqualTo(shader.isSupported));
        Assert.That((bool)report["error"], Is.EqualTo(ShaderUtil.ShaderHasError(shader)));
        Assert.That(((JArray)report["messages"]).Count, Is.EqualTo(Math.Min(6, (int)report["count"])));
    }

    [Test]
    public void UnityErrorFallbackCannotBeReportedAsACleanShader()
    {
        var report = Describe(Shader.Find("Hidden/InternalErrorShader"));
        Assert.That((bool)report["error"], Is.True);
        Assert.That((long)report["assetRevision"], Is.GreaterThanOrEqualTo(0));
    }
}
