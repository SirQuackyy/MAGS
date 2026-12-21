// Read-only receipt checks against the marked Pier test lab. No AssetDatabase
// mutation, temporary scene, serialized edits, or user project is needed.
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using NUnit.Framework;

public class PreviewMoveReceiptTests
{
    const string Destination="Assets/Lantern.prefab";
    const string Vacant="Assets/Unused import receipt fixture.prefab";
    MethodInfo verify;
    string expected;

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs"))
            Assert.Ignore("Only the disposable Pier lab is supported.");
        Assert.IsTrue(File.Exists(Destination) && File.Exists(Destination+".meta"));
        Assert.IsFalse(File.Exists(Vacant) || File.Exists(Vacant+".meta"));
        var api=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.EditorAssets")).FirstOrDefault(t=>t!=null);
        Assert.IsNotNull(api);
        verify=api.GetMethod("VerifiedMoveImporter",BindingFlags.NonPublic|BindingFlags.Static);
        Assert.IsNotNull(verify);
        using (var sha=SHA256.Create())
        using (var file=File.OpenRead(Destination+".meta"))
            expected=BitConverter.ToString(sha.ComputeHash(file)).Replace("-", "").ToLowerInvariant();
    }

    object Verify(string from,string importer) => verify.Invoke(null,new object[]{from,Destination,importer});

    [Test]
    public void ExactRetainedImporterIsRequired()
    {
        Assert.AreEqual(expected,Verify(Vacant,expected));
        var changed=Assert.Throws<TargetInvocationException>(()=>Verify(Vacant,new string('0',64)));
        Assert.AreEqual("CliException",changed.InnerException?.GetType().Name);
        StringAssert.Contains("importer changed",changed.InnerException.Message);
    }

    [Test]
    public void ReusedOriginalPathIsNotAConfirmedMove()
    {
        var error=Assert.Throws<TargetInvocationException>(()=>Verify(Destination,expected));
        Assert.AreEqual("CliException",error.InnerException?.GetType().Name);
        StringAssert.Contains("original asset",error.InnerException.Message);
    }
}
