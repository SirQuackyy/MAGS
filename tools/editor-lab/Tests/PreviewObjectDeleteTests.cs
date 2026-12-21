using System;
using System.IO;
using System.Linq;
using System.Reflection;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object=UnityEngine.Object;

// Only in an isolated, newly created subtree of the test runner's untitled
// active scene. A preview scene would bypass the production main-stage guard.
// The real editor_objects route separately checks epoch, role and hierarchy.
public class PreviewObjectDeleteTests
{
    const BindingFlags Static=BindingFlags.Public|BindingFlags.NonPublic|BindingFlags.Static;
    Type api;
    Scene scene;
    Object[] priorSelection;
    GameObject fixture, lamp, twin;

    object Call(string name,params object[] args) => api.GetMethod(name,Static).Invoke(null,args);
    string Review()
    {
        var reply=Call("Review",lamp,7L,9L);
        var token=reply.GetType().GetProperty("Item",new[]{typeof(string)}).GetValue(reply,new object[]{"token"});
        return token.ToString();
    }
    void Confirm(string token,long revision=7,long tree=9) => Call("Confirm",lamp,revision,tree,token);
    static void Reject(Action write)
    {
        var error=Assert.Throws<TargetInvocationException>(()=>write());
        Assert.AreEqual("CliException",error.InnerException?.GetType().Name,error.ToString());
    }

    [SetUp]
    public void SetUp()
    {
        if (!File.Exists(".mags-disposable") || !File.Exists("Assets/Editor/PierLab.cs") ||
            EditorApplication.isPlayingOrWillChangePlaymode)
            Assert.Ignore("Only the disposable EditMode lab is supported.");
        api=AppDomain.CurrentDomain.GetAssemblies()
            .Select(a=>a.GetType("Studio.AgentBridge.EditorObjectDelete")).FirstOrDefault(t=>t!=null);
        Assert.IsNotNull(api,"Expected the reviewed deletion bridge");
        scene=SceneManager.GetActiveScene();
        Assert.IsTrue(scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path)
            && !EditorSceneManager.IsPreviewScene(scene),"Expected the test runner's unsaved scratch scene");
        priorSelection=Selection.objects;
        fixture=new GameObject("Disposable delete fixture");
        lamp=new GameObject("Lantern");
        lamp.transform.SetParent(fixture.transform);
        twin=new GameObject("Lantern");
        twin.transform.SetParent(fixture.transform);
        Assert.IsTrue(lamp.scene==scene && twin.scene==scene && scene.path=="");
        lamp.AddComponent<BoxCollider>();
        Selection.activeGameObject=lamp;
    }

    [TearDown]
    public void TearDown()
    {
        if (!fixture) return;
        Selection.objects=priorSelection;
        foreach (var child in fixture.GetComponentsInChildren<Transform>(true)) Undo.ClearUndo(child.gameObject);
        Object.DestroyImmediate(fixture);
    }

    // Never clear dirtiness or save a scene to manufacture a clean result.
    // Run first within this fixture, while a natural clean baseline is possible.
    [Test, Order(-100)]
    public void NaturallyCleanScratchSceneReturnsToCleanAfterOneUndo()
    {
        if (scene.isDirty) Assert.Ignore("The runner scratch scene was already dirty. Clean baseline unavailable.");
        var token=Review();
        Assert.IsFalse(scene.isDirty,"Read-only review dirtied the scene");
        Confirm(token);
        Assert.IsTrue(!lamp && twin && scene.isDirty);
        Undo.PerformUndo();
        Assert.AreEqual(2,fixture.transform.childCount);
        Assert.AreEqual(1,fixture.GetComponentsInChildren<BoxCollider>(true).Length);
        Assert.IsFalse(scene.isDirty,"One Undo did not restore the original clean state");
    }

    static GameObject LabPrefab()
    {
        if (!File.Exists("Assets/North Pier.unity") || !File.Exists("Assets/Lantern.prefab"))
            Assert.Ignore("Requires the generated North Pier lab prefab");
        var asset=AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Lantern.prefab");
        Assert.IsTrue(asset && EditorUtility.IsPersistent(asset));
        return asset;
    }

    // Check source bytes without saving, changing import settings or creating
    // assets. The test hierarchy owns only instances and shared references.
    static string[] SourceDigests()
    {
        using var digest=System.Security.Cryptography.SHA256.Create();
        return new[]{"Assets/Lantern.prefab","Assets/Lantern.prefab.meta","Assets/Amber.mat","Assets/Amber.mat.meta"}
            .Select(path=>{
                using var stream=File.OpenRead(path);
                return Convert.ToBase64String(digest.ComputeHash(stream));
            }).ToArray();
    }

    [Test]
    public void OneUndoRestoresNestedLeafMeshMaterialAndBothDirectionsOfSceneReferences()
    {
        var prefab=LabPrefab();
        var original=SourceDigests();
        var mesh=prefab.GetComponent<MeshFilter>().sharedMesh;
        var material=prefab.GetComponent<MeshRenderer>().sharedMaterial;
        Assert.IsTrue(mesh && material);
        Assert.AreEqual("Assets/Amber.mat",AssetDatabase.GetAssetPath(material));
        var shelf=new GameObject("Shelf").transform;
        shelf.SetParent(fixture.transform,false);
        shelf.localPosition=new Vector3(2,1,-3);
        lamp.transform.SetParent(shelf,false);
        twin.transform.SetParent(shelf,false);
        lamp.transform.localPosition=new Vector3(.5f,1,.25f);
        lamp.GetComponent<BoxCollider>().size=new Vector3(2,3,4);
        MeshRenderer Attach(GameObject go,Transform anchor)
        {
            go.AddComponent<MeshFilter>().sharedMesh=mesh;
            var renderer=go.AddComponent<MeshRenderer>();
            renderer.sharedMaterial=material;
            renderer.probeAnchor=anchor;
            return renderer;
        }
        var reviewed=Attach(lamp,twin.transform);
        var peer=Attach(twin,lamp.transform);
        var lod=fixture.AddComponent<LODGroup>();
        lod.SetLODs(new[]{new LOD(.2f,new Renderer[]{peer,reviewed})});
        lod.RecalculateBounds();
        Selection.activeGameObject=lamp;
        var token=Review();
        Confirm(token);
        Assert.IsTrue(!lamp && !reviewed && peer && !peer.probeAnchor);
        Assert.AreEqual(1,shelf.childCount);
        Assert.AreSame(twin.transform,shelf.GetChild(0));
        Assert.IsTrue(lod.GetLODs()[0].renderers.All(r=>!r || r==peer));
        Undo.PerformUndo();
        Assert.AreEqual(2,shelf.childCount);
        var restored=shelf.GetChild(0).gameObject;
        Assert.AreNotSame(twin,restored);
        Assert.AreSame(twin.transform,shelf.GetChild(1));
        Assert.AreEqual("Lantern",restored.name);
        Assert.AreEqual(new Vector3(.5f,1,.25f),restored.transform.localPosition);
        Assert.AreEqual(new Vector3(2,3,4),restored.GetComponent<BoxCollider>().size);
        Assert.AreSame(mesh,restored.GetComponent<MeshFilter>().sharedMesh);
        var restoredRenderer=restored.GetComponent<MeshRenderer>();
        Assert.AreSame(material,restoredRenderer.sharedMaterial);
        Assert.AreSame(twin.transform,restoredRenderer.probeAnchor);
        Assert.AreSame(restored.transform,peer.probeAnchor);
        CollectionAssert.AreEqual(new Renderer[]{peer,restoredRenderer},lod.GetLODs()[0].renderers);
        CollectionAssert.AreEqual(original,SourceDigests());
    }

    [Test]
    public void DirtySiblingEditsBeforeAndAfterDeleteRemainIndependentUndoSteps()
    {
        var peer=twin.transform;
        var original=peer.localPosition;
        var earlier=new Vector3(1,2,3);
        var later=new Vector3(4,5,6);
        try
        {
            Undo.IncrementCurrentGroup();
            Undo.RecordObject(peer,"Disposable sibling before Delete");
            peer.localPosition=earlier;
            Undo.FlushUndoRecordObjects();
            int before=Undo.GetCurrentGroup();
            Assert.IsTrue(scene.isDirty,"Expected an actual earlier dirty edit");
            var token=Review();
            Confirm(token);
            Assert.IsTrue(!lamp && twin && scene.isDirty);
            Assert.Greater(Undo.GetCurrentGroup(),before+1,"Delete did not open and close its own group");

            // Intentionally do not start another group here. Delete must have
            // closed its own even if the next tool runs in the same update.
            Undo.RecordObject(peer,"Disposable sibling after Delete");
            peer.localPosition=later;
            Undo.FlushUndoRecordObjects();
            Undo.IncrementCurrentGroup();
            Undo.PerformUndo();
            Assert.AreEqual(earlier,peer.localPosition);
            Assert.AreEqual(1,fixture.transform.childCount,"Undo of the next edit also restored Delete");
            Undo.PerformUndo();
            Assert.AreEqual(2,fixture.transform.childCount);
            Assert.AreEqual(1,fixture.GetComponentsInChildren<BoxCollider>(true).Length);
            Assert.AreEqual(earlier,peer.localPosition,"Delete also undid the earlier sibling edit");
            Assert.IsTrue(scene.isDirty,"Undo lost the pre-existing dirty edit");
            Undo.PerformUndo();
            Assert.AreEqual(original,peer.localPosition);
            Assert.AreEqual(2,fixture.transform.childCount);
        }
        finally { if (peer) Undo.ClearUndo(peer); }
    }

    [Test]
    public void ReturningToTheSameSelectionAfterExpiryRequiresNewReview()
    {
        var original=Review();
        var offer=api.GetField("pending",Static).GetValue(null);
        const BindingFlags fields=BindingFlags.Instance|BindingFlags.Public|BindingFlags.NonPublic;
        Assert.AreEqual(original,offer.GetType().GetField("token",fields).GetValue(offer));
        Assert.AreSame(lamp,offer.GetType().GetField("target",fields).GetValue(offer));
        var expiry=offer.GetType().GetField("expires",fields);
        Assert.Greater((double)expiry.GetValue(offer),EditorApplication.timeSinceStartup);
        var group=Undo.GetCurrentGroup();
        var dirty=scene.isDirty;
        Selection.activeGameObject=twin;
        // Expire only our own offer instead of sleeping or shifting OS focus.
        expiry.SetValue(offer,EditorApplication.timeSinceStartup-1);
        Selection.activeGameObject=lamp;
        Reject(()=>Confirm(original));
        Reject(()=>Confirm(original));
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.AreEqual(dirty,scene.isDirty);
        Assert.IsTrue(lamp && twin);
        var fresh=Review();
        Assert.AreNotEqual(original,fresh);
        Reject(()=>Confirm(original));
        Confirm(fresh);
        Assert.IsTrue(!lamp && twin);
        Undo.PerformUndo();
        Assert.AreEqual(2,fixture.transform.childCount);
        Assert.AreEqual(1,fixture.GetComponentsInChildren<BoxCollider>(true).Length);
    }

    [TestCase("object")]
    [TestCase("component")]
    [TestCase("parent")]
    public void HiddenTargetsAndAncestryBlockBothReviewAndConfirmation(string part)
    {
        var token=Review();
        var dirty=scene.isDirty;
        var owner=part=="object" ? (Object)lamp :
            part=="component" ? (Object)lamp.GetComponent<BoxCollider>() : fixture;
        var original=owner.hideFlags;
        try
        {
            owner.hideFlags=part=="component" ? HideFlags.HideInInspector : HideFlags.HideInHierarchy;
            Selection.activeGameObject=lamp;
            var group=Undo.GetCurrentGroup();
            var afterHiding=scene.isDirty;
            Reject(()=>Confirm(token));
            Reject(()=>Review());
            Assert.AreEqual(group,Undo.GetCurrentGroup());
            Assert.AreEqual(afterHiding,scene.isDirty);
            Assert.IsTrue(lamp && twin);
        }
        finally { if (owner) owner.hideFlags=original; }
        if (dirty) Assert.IsTrue(scene.isDirty);
    }

    [TestCase(false)]
    [TestCase(true)]
    public void NativeHierarchyEyeAndPickingLockProtectTheExactSelectedLeaf(bool picking) =>
        CheckVisibility(picking,false);

    [TestCase(false)]
    [TestCase(true)]
    public void NativeHierarchyEyeAndPickingLockOnGrandparentProtectTheReviewedLeaf(bool picking) =>
        CheckVisibility(picking,true);

    void CheckVisibility(bool picking,bool ancestor)
    {
        var visibility=SceneVisibilityManager.instance;
        var leaf=lamp;
        var protectedNode=leaf;
        if (ancestor)
        {
            protectedNode=new GameObject("Locked shelf");
            protectedNode.transform.SetParent(fixture.transform,false);
            var branch=new GameObject("Intermediate group");
            branch.transform.SetParent(protectedNode.transform,false);
            leaf.transform.SetParent(branch.transform,false);
            Assert.AreSame(protectedNode.transform,leaf.transform.parent.parent);
        }
        Selection.activeGameObject=leaf;
        var selected=Selection.objects;
        bool Hidden(GameObject go) => visibility.IsHidden(go);
        bool Locked(GameObject go) => visibility.IsPickingDisabled(go);
        var hidden=Hidden(protectedNode);
        var locked=Locked(protectedNode);
        var twinHidden=Hidden(twin);
        var twinLocked=Locked(twin);
        if (hidden || locked) Assert.Ignore("The scratch hierarchy already has inherited protection.");
        void Protect(bool value)
        {
            if (picking)
            {
                if (value) visibility.DisablePicking(protectedNode,false);
                else visibility.EnablePicking(protectedNode,false);
            }
            else
            {
                if (value) visibility.Hide(protectedNode,false);
                else visibility.Show(protectedNode,false);
            }
            // A failure due to selection loss is not evidence of a visibility guard.
            Selection.activeGameObject=leaf;
            Assert.AreSame(leaf,Selection.activeGameObject);
            Assert.AreEqual(1,Selection.objects.Length);
            Assert.AreEqual(!picking && value,Hidden(protectedNode));
            Assert.AreEqual(picking && value,Locked(protectedNode));
            Assert.AreEqual(twinHidden,Hidden(twin));
            Assert.AreEqual(twinLocked,Locked(twin));
        }
        try
        {
            Protect(true);
            // Require a read-only refusal first. Never ask a bridge that
            // accepts a protected selection to delete that selection here.
            Reject(()=>Review());
            Protect(false);
            var token=Review();
            Protect(true);
            var group=Undo.GetCurrentGroup();
            var dirty=scene.isDirty;
            Reject(()=>Confirm(token));
            Assert.AreEqual(group,Undo.GetCurrentGroup());
            Assert.AreEqual(dirty,scene.isDirty);
            Assert.IsTrue(leaf && twin);
            Assert.AreSame(leaf,Selection.activeGameObject);
            Protect(false);
            Reject(()=>Confirm(token));
            Assert.IsTrue(leaf && twin);
        }
        finally
        {
            // Restore only the node changed here. Global ShowAll/EnableAll or
            // an Undo here could change another object's visibility state.
            if (protectedNode)
            {
                if (Hidden(protectedNode)!=hidden) visibility.Show(protectedNode,false);
                if (Locked(protectedNode)!=locked) visibility.EnablePicking(protectedNode,false);
            }
            Selection.objects=selected;
            Assert.IsTrue(leaf && twin);
            Assert.AreEqual(hidden,Hidden(protectedNode));
            Assert.AreEqual(locked,Locked(protectedNode));
            Assert.AreEqual(twinHidden,Hidden(twin));
            Assert.AreEqual(twinLocked,Locked(twin));
            Assert.AreSame(leaf,Selection.activeGameObject);
        }
    }

    [Test]
    public void PrefabDescendantAndAnAddedLeafUnderTheInstanceAreProtected()
    {
        var asset=LabPrefab();
        var source=SourceDigests();
        var instance=(GameObject)PrefabUtility.InstantiatePrefab(asset,scene);
        Assert.IsTrue(instance && instance.scene==scene);
        instance.transform.SetParent(fixture.transform,false);
        var child=instance.GetComponentsInChildren<Transform>(true)
            .First(t=>t!=instance.transform && t.childCount==0).gameObject;
        Assert.IsTrue(PrefabUtility.IsPartOfPrefabInstance(child));
        var linked=PrefabUtility.GetCorrespondingObjectFromSource(child);
        Assert.IsTrue(linked && EditorUtility.IsPersistent(linked));
        Selection.activeGameObject=child;
        var group=Undo.GetCurrentGroup();
        Reject(()=>Call("Review",child,7L,9L));
        Assert.IsTrue(child && child.transform.IsChildOf(instance.transform));
        Assert.AreSame(linked,PrefabUtility.GetCorrespondingObjectFromSource(child));
        Selection.activeGameObject=lamp;
        var token=Review();
        lamp.transform.SetParent(instance.transform,false);
        Reject(()=>Confirm(token));
        Reject(()=>Review());
        Assert.AreEqual(group,Undo.GetCurrentGroup());
        Assert.IsTrue(lamp && twin && child && instance);
        Assert.AreEqual(PrefabInstanceStatus.Connected,PrefabUtility.GetPrefabInstanceStatus(instance));
        CollectionAssert.AreEqual(source,SourceDigests());
    }

    [Test]
    public void DeleteOnlyTheReviewedLeafAndUndoOnce()
    {
        var token=Review();
        Assert.AreEqual(2,fixture.transform.childCount);
        Confirm(token);
        Assert.IsTrue(!lamp && twin && scene.isDirty);
        Assert.AreEqual(1,fixture.transform.childCount);
        Reject(()=>Confirm(token));
        Undo.PerformUndo();
        Assert.AreEqual(2,fixture.transform.childCount);
        Assert.IsTrue(twin);
        Assert.AreEqual(1,fixture.GetComponentsInChildren<BoxCollider>(true).Length);
    }

    [Test]
    public void SupersededAndStaleOffersCannotRemoveEitherTwin()
    {
        var first=Review();
        var fresh=Review();
        Reject(()=>Confirm(first));
        Reject(()=>Confirm(fresh,8,9));
        Reject(()=>Confirm(fresh));
        Reject(()=>Confirm(Review(),7,10));
        var switched=Review();
        Selection.activeGameObject=twin;
        Reject(()=>Confirm(switched));
        Selection.activeGameObject=lamp;
        var modified=Review();
        lamp.GetComponent<BoxCollider>().size=Vector3.one*2f;
        Reject(()=>Confirm(modified));
        Assert.IsTrue(lamp && twin);
        Assert.AreEqual(2,fixture.transform.childCount);
    }

    [Test]
    public void OwnerAndHierarchyChangesInvalidateTheReviewedTwin()
    {
        var layer=Review();
        lamp.layer=lamp.layer==0 ? 2 : 0;
        Reject(()=>Confirm(layer));
        var activity=Review();
        lamp.SetActive(false);
        Reject(()=>Confirm(activity));
        lamp.SetActive(true);
        var parent=Review();
        fixture.name+=" changed";
        Reject(()=>Confirm(parent));
        var order=Review();
        twin.transform.SetAsFirstSibling();
        Reject(()=>Confirm(order));
        var protectedParent=Review();
        fixture.hideFlags=HideFlags.NotEditable;
        Reject(()=>Confirm(protectedParent));
        Reject(()=>Review());
        fixture.hideFlags=HideFlags.None;
        Assert.IsTrue(lamp && twin);
        Assert.AreEqual(2,fixture.transform.childCount);
    }

    [Test]
    public void HiddenChildrenMultiSelectionAndProtectedObjectsAreRefused()
    {
        var token=Review();
        twin.transform.SetParent(lamp.transform);
        twin.hideFlags=HideFlags.HideInHierarchy;
        Reject(()=>Confirm(token));
        Reject(()=>Review());
        twin.hideFlags=HideFlags.None;
        twin.transform.SetParent(fixture.transform);
        Selection.objects=new Object[]{lamp,twin};
        Reject(()=>Review());
        Selection.activeGameObject=lamp;
        lamp.hideFlags=HideFlags.NotEditable;
        Reject(()=>Review());
        lamp.hideFlags=HideFlags.None;
        Assert.IsTrue(lamp && twin);
    }
}
