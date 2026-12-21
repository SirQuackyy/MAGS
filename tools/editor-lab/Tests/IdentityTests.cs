using NUnit.Framework;
using UnityEditor;
using UnityEngine;

public class IdentityTests
{
    [Test] public void EditorVersion() => Assert.AreEqual("6000.5.10f1", Application.unityVersion);

    [Test] public void InstalledBridge()
    {
        var bridge = UnityEditor.PackageManager.PackageInfo.FindForAssetPath("Packages/com.studio.agentbridge/package.json");
        Assert.AreEqual("com.studio.agentbridge", bridge.name);
    }
}
