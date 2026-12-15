#if UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX
using System;
using System.Linq;
using System.Reflection;
using NUnit.Framework;

// Exercise the actual package through its internal type. The fixture
// intentionally has no assembly reference to either version of AgentBridge.
public class PreviewFrameSlotTests
{
    Type type;
    object slot;

    [SetUp]
    public void SetUp()
    {
        type = AppDomain.CurrentDomain.GetAssemblies()
            .Select(assembly => assembly.GetType("Studio.AgentBridge.PreviewFrameSlot"))
            .FirstOrDefault(t => t != null);
        if (type == null) Assert.Ignore("This package lacks the Scene publication slot");
        slot = Activator.CreateInstance(type, true);
    }

    bool Offer(long id, byte[] frame, bool replace, out byte[] displaced)
    {
        object[] args = { id, frame, replace, null };
        bool accepted = (bool)type.GetMethod("Offer").Invoke(slot, args);
        displaced = (byte[])args[3];
        return accepted;
    }

    byte[] Take()
    {
        object[] args = { null, 0 };
        bool accepted = (bool)type.GetMethod("TryTake").Invoke(slot, args);
        return accepted ? (byte[])args[0] : null;
    }

    [Test]
    public void ADelayedReadbackCannotRewindTheCamera()
    {
        byte[] first = { 1 }, third = { 3 }, late = { 2 };
        Assert.IsTrue(Offer(19913, first, true, out _));
        Assert.AreSame(first, Take());
        Assert.IsTrue(Offer(19915, third, true, out _));
        Assert.IsFalse(Offer(19914, late, true, out var displaced));
        Assert.IsNull(displaced);
        Assert.AreSame(third, Take());
        Assert.IsFalse(Offer(19915, third, true, out _));
        Assert.IsNull(Take());
    }

    [Test]
    public void SceneReclaimsObsoleteBuffersAndSplitKeepsItsWaitingFrame()
    {
        byte[] first = { 1 }, next = { 2 }, other = { 3 };
        Assert.IsTrue(Offer(1, first, true, out _));
        Assert.IsTrue(Offer(2, next, true, out var stale));
        Assert.AreSame(first, stale);
        Assert.IsFalse(Offer(3, other, false, out var split));
        Assert.IsNull(split);
        Assert.AreSame(next, Take());
        type.GetMethod("CompleteAdding").Invoke(slot, null);
        Assert.IsFalse(Offer(4, first, true, out _));
        Assert.IsNull(Take());
    }
}
#endif
