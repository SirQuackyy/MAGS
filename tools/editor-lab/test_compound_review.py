"""Offline evidence and protocol tests. No Editor, mailbox or Unity file writes."""
from contextlib import ExitStack
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import compound_review as c


def fake_bytes(angles):
    # In-memory fragments only, for the read-only scalar delta checker.
    out = [b"--- !u!1001 &167173607\n"]
    for key, value in zip("xyzw", c.quaternion(angles)):
        out.extend([
            b"    - target: {fileID: 7813200689646720730, guid: 09122e1349d26439bb5cd24d8cb5eae6, type: 3}\n",
            f"      propertyPath: m_LocalRotation.{key}\n".encode(),
            f"      value: {value:.8g}\n".encode(),
        ])
    return b"".join(out + [b"--- !u!1001 &996887595\n", b"sibling-unchanged\n"])


def graph(angles, dirty=False):
    def lantern(sign, expected):
        fields = dict(m_LocalPosition=[1.4*sign, 1.6, .9*sign], m_LocalScale=[.7, 1, .45],
                      m_LocalRotation=c.quaternion(expected))
        components = [dict(fullType="UnityEngine.Transform", fields=fields),
                      dict(fullType="UnityEngine.Light"),
                      dict(fullType="UnityEngine.Rendering.Universal.UniversalAdditionalLightData")]
        return dict(name=c.LANTERN, active=True, prefabSource=c.PREFAB, components=components)

    return dict(source="loadedScenes", truncated=False,
                scenes=[dict(path=c.SCENE, isActive=True, isDirty=dirty)],
                roots=[dict(scene=c.SCENE, name="Pier", children=[
                    lantern(1, angles), lantern(-1, [0, 0, 0])])])


def rows():
    return [dict(name="Pier", id=c.PARENT, depth=0, scene=c.SCENE)] + [
        dict(name=c.LANTERN, depth=1, id=k, scene=c.SCENE, prefab=True)
        for k in [c.TARGET, c.OTHER]]


class Peer(c.Attached):
    def __init__(self, root):
        self.root = root
        self.epoch = "a"*32
        self.steps = []
        self.writes = []
        self.revision = 1
        self.angles = c.BEFORE
        self.saved = self.dirty = self.chosen = False
        self.fail = None
        self.change = None

    def send(self, command, **args):
        op = args.get("action", command)
        self.steps.append(op)
        if op == "scene_graph":
            if "scenePath" in args or "prefabPath" in args or not args["includeFields"]:
                raise AssertionError("Unexpected scene open or incomplete field proof")
            return graph(self.angles, self.dirty)
        if op == "ping":
            return dict(pid=123, projectPath=str(self.root), unityVersion=c.VERSION,
                        isPlaying=False, commands=["scene_graph","editor_objects"], epoch=self.epoch)
        if op not in ("snapshot", "status"):
            self.writes.append(op)
            if args["revision"] != self.revision or args["id"] != c.TARGET:
                raise AssertionError("Wrong gesture scope")
            if op == "select":
                self.chosen = True
                self.revision += 1
            elif op == "begin":
                pass
            elif op == "commit":
                if (args["gesture"],args["field"],args["axis"],args["value"]) != ("e"*32,"rotation",0,20):
                    raise AssertionError("Wrong edit")
                self.revision += 1
                self.dirty, self.angles = True, c.AFTER
            elif op == "save":
                self.revision += 1
                self.dirty = False
                self.saved = True
            else:
                raise AssertionError("Unsupported operation")
        if op == self.fail:
            raise TimeoutError("Unknown result")
        sel = dict(name=c.LANTERN, id=c.TARGET, scene=c.SCENE, parent=c.PARENT,
                   position=[1.4,1.6,.9], rotation=self.angles, scale=[.7,1,.45], light=3,
                   dirty=self.dirty, prefab=True, overrides=True)
        result = dict(epoch=self.epoch, dirty=self.dirty, activeScene=c.SCENE, paused=False,
                      playing=False, sceneSet=str(self.dirty), treeRevision=1, revision=self.revision,
                      selection=sel if self.chosen else None, limited=False, rows=rows(), gesture="e"*32)
        if self.change:
            self.change(op,result)
        return result

    def ping(self):
        self.pid = 123
        super().ping()


class CompoundTests(unittest.TestCase):
    def test_independent_reference_and_exact_delta(self):
        expected = [0.16953202250, 0.21315140987, -0.03758434454, 0.96146387705]
        c.vector(c.quaternion(c.AFTER), expected, 1e-9)
        a, b = map(fake_bytes, (c.BEFORE,c.AFTER))
        c.vector(c.saved_delta(a,b)[1],expected)
        for changed in (a, b+b"extra", b.replace(b"sibling-unchanged",b"changed"),
                        b.replace(b"167173607",b"996887595"), fake_bytes([21,25,0]),
                        b.replace(b"m_LocalRotation.w",b"m_LocalRotation.x")):
            with self.assertRaises(ValueError):
                c.saved_delta(a,changed)

    def test_wrong_sibling_collider_partial_or_extra_scenes_refused(self):
        good = graph(c.AFTER)
        c.graph(good,c.AFTER,False)
        for i in range(5):
            sample = copy.deepcopy(good)
            twins = sample["roots"][0]["children"]
            if i == 0:
                twins.reverse()
            elif i == 1:
                twins[0]["components"].append(dict(fullType="UnityEngine.BoxCollider"))
            elif i == 2:
                sample["truncated"] = True
            elif i == 3:
                sample["scenes"].append(sample["scenes"][0])
            else:
                twins[1]["components"][0]["fields"]["m_LocalRotation"] = c.quaternion(c.BEFORE)
            with self.subTest(case=i), self.assertRaises(ValueError):
                c.graph(sample,c.AFTER,False)
        for bad in (rows()+[rows()[1]], rows()[:1]+list(reversed(rows()[1:])), rows()[1:]):
            with self.assertRaises(ValueError):
                c.rows(dict(limited=False,rows=bad))

    def fixture(self):
        stack = self.enterContext(ExitStack())
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(dir="."))).resolve()
        (root/"Library").mkdir()
        peer = Peer(root)
        a,b = map(fake_bytes,(c.BEFORE,c.AFTER))
        stored = {"scene.meta": b"fixture", "before.unity":a}
        def read(path):
            if path==root/c.SCENE:
                return b if peer.saved else a
            return stored[path.name]
        stack.enter_context(patch.object(c,"sources",return_value="same"))
        stack.enter_context(patch.object(c,"read",side_effect=read))
        stack.enter_context(patch.object(c,"store",side_effect=lambda _,name,data:stored.update({name:data})))
        stack.enter_context(patch.object(c,"BASE",c.sha(a)))
        stack.enter_context(patch.dict(c.FIXED,{c.SCENE+".meta":c.sha(stored["scene.meta"])}))
        return peer,stored,lambda:c.record(peer,root,a,"same")

    def test_one_commit_one_save_and_clean_second_observation(self):
        peer,stored,record = self.fixture()
        manifest = record()
        self.assertEqual(peer.writes,["select","begin","commit","save"])
        stored["verified.json"] = json.dumps(manifest).encode()
        pair = c.validated_pair(peer.root, stored["after.unity"])
        self.assertEqual(pair["records"][0]["id"],c.TARGET)
        with self.assertRaises(ValueError):
            c.validated_pair(peer.root,stored["before.unity"])
        peer.writes.clear()
        peer.chosen = False
        _,_,proof = peer.check(c.AFTER,False)
        c.vector(proof[0], manifest["quaternionAfter"])
        self.assertEqual(peer.writes,[])

    def test_lost_receipt_blocks_all_further_writes_even_on_manual_reentry(self):
        for op in ("begin","commit","save"):
            peer,stored,record = self.fixture()
            peer.fail = op
            with self.subTest(lost=op),self.assertRaises(TimeoutError):
                record()
            self.assertEqual(peer.writes[-1],op)
            self.assertEqual(peer.writes.count(op),1)
            self.assertNotIn("after.unity",stored)
            sent = list(peer.writes)
            # An old or uncertain outcome never permits another dispatch.
            peer.fail = None
            peer.dirty = peer.saved = False
            peer.angles = c.BEFORE
            with self.assertRaises(FileExistsError):
                record()
            self.assertEqual(peer.writes,sent)

    def test_late_prefab_event_allows_only_an_identical_second_read(self):
        for mode in ("once", "twice", "changed"):
            peer,stored,record = self.fixture()
            seen = 0
            def event(op, state):
                nonlocal seen
                if not peer.dirty:
                    return
                if op == "status":
                    seen += 1
                if seen:
                    state["treeRevision"] = 2 + int(mode == "twice" and seen > 1)
                    if mode == "changed" and op == "snapshot":
                        state["rows"][0]["name"] = "Other parent"
            peer.change = event
            with self.subTest(mode=mode):
                if mode == "once":
                    record()
                    self.assertEqual(peer.writes, ["select", "begin", "commit", "save"])
                else:
                    with self.assertRaises(ValueError):
                        record()
                    self.assertEqual(peer.writes, ["select", "begin", "commit"])
                    self.assertNotIn("after.unity", stored)

    def test_changed_owner_revision_or_selection_blocks_save(self):
        for mode in ("epoch","revision","sibling"):
            peer,stored,record = self.fixture()
            def replace(op,state):
                if op=="snapshot" and state["dirty"]:
                    if mode=="sibling":
                        state["selection"]["id"]=c.OTHER
                    elif mode=="revision":
                        state["revision"]+=1
                    else:
                        state["epoch"]="b"*32
            peer.change=replace
            with self.subTest(mode=mode),self.assertRaises(ValueError):
                record()
            self.assertEqual(peer.writes,["select","begin","commit"])
            self.assertNotIn("after.unity",stored)


if __name__ == "__main__":
    unittest.main()
