#if UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX
using System;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEngine;
using Object = UnityEngine.Object;

// Only the hidden disposable camera is used here. Selection, Undo and the
// gameplay camera must never be involved in preview navigation.
public class PreviewFlyTests
{
    Camera camera;
    MethodInfo fly;

    [SetUp]
    public void SetUp()
    {
        var command=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.ViewportCommand")).FirstOrDefault(t=>t!=null);
        if (command==null) Assert.Ignore("Preview unavailable on this Editor");
        fly=command.GetMethod("Fly",BindingFlags.NonPublic|BindingFlags.Static);
        Assert.That(fly,Is.Not.Null);
        var hidden=new GameObject("Disposable fly test") { hideFlags=HideFlags.HideAndDontSave };
        camera=hidden.AddComponent<Camera>();
        camera.enabled=false;
    }

    [TearDown]
    public void TearDown()
    {
        if (camera) Object.DestroyImmediate(camera.gameObject);
    }

    void Move(int keys, float x=0, float y=0, int speed=100, long elapsed=25)
    {
        fly.Invoke(null,new object[]{camera,x,y,keys,speed,elapsed});
    }

    [TestCase(false)]
    [TestCase(true)]
    public void LookAndDiagonalMoveShareTheNewHeadingAndDoNotOrbit(bool orthographic)
    {
        camera.orthographic=orthographic;
        camera.orthographicSize=8;
        var origin=new Vector3(3,5,7);
        camera.transform.position=origin;
        Move(1|8,.375f,.1f);
        var turn=Quaternion.Euler(-14,90,0);
        Assert.That(Quaternion.Angle(camera.transform.rotation,turn),Is.LessThan(.05f));
        var expected=origin+turn*(Vector3.forward+Vector3.right).normalized*.1f;
        Assert.That(Vector3.Distance(camera.transform.position,expected),Is.LessThan(.00001f));
        Assert.That(camera.orthographic,Is.EqualTo(orthographic));
        Assert.That(camera.orthographicSize,Is.EqualTo(8));
    }

    [TestCase(1,0,0,1)]
    [TestCase(2,-1,0,0)]
    [TestCase(4,0,0,-1)]
    [TestCase(8,1,0,0)]
    [TestCase(16,0,-1,0)]
    [TestCase(32,0,1,0)]
    [TestCase(5,0,0,0)]
    [TestCase(10,0,0,0)]
    [TestCase(48,0,0,0)]
    public void EachPacketUsesOnlyHeldKeys(int keys,int x,int y,int z)
    {
        Move(keys);
        var expected=new Vector3(x,y,z)*.1f;
        Assert.That(Vector3.Distance(camera.transform.position,expected),Is.LessThan(.00001f));
        Move(0,.03f,.02f);
        Assert.That(Vector3.Distance(camera.transform.position,expected),Is.LessThan(.00001f));
    }

    [Test]
    public void StallsCannotAccumulateMovementAndShiftOnlyBoostsHeldAxes()
    {
        Move(1|64,speed:500,elapsed:5000);
        Assert.That(camera.transform.position.z,Is.EqualTo(1.44f).Within(.0001f));
        Move(64);
        Move(1,elapsed:-50);
        Assert.That(camera.transform.position.z,Is.EqualTo(1.44f).Within(.0001f));
    }
}
#endif
