"""Offline negative checks for linked sun receipts and original overrides."""
import unittest
import lighting_instance as lab


class LinkedSun(unittest.TestCase):
    def test_receipt_needs_the_reviewed_instance_and_the_exact_prefab(self):
        link=dict(id="GlobalObjectId_primary",asset="Evening sun.prefab",count=2,overrides=2)
        def check(**updates):
            lab.instance({"instance":dict(link,**updates)},link["id"])
        check()
        for k,v in [("id","GlobalObjectId_sibling"),("asset","other.prefab"),("count",1),("overrides",1),
                    ("overrides",True),("count",2.0)]:
            with self.subTest(field=k), self.assertRaises(RuntimeError):
                check(**{k:v})

    def test_rejects_a_different_undo_operation_or_sibling_change(self):
        row=dict(name="Restore reviewed sun",pid=4,epoch="lab",group=9,redo=False,
                 intensity=3.5,samples=4,siblingUnchanged=True)
        lab.observed(row,"lab",4,1)
        lab.observed(dict(row,name="Apply reviewed sun",intensity=1.7),"lab",4,2)
        for field,value in [("name","Selection"),("pid",7),("epoch","other"),("group",True),
                ("redo",True),("intensity",1.7),("samples",0),("siblingUnchanged",False)]:
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                lab.observed(dict(row,**{field:value}),"lab",4,1)

    def test_follow_pages_and_reject_a_lost_or_changed_unrelated_override(self):
        rows=[dict(type="UnityEngine.Light",key="sun",prefabOrigin="source",enabled=True)]
        pages=[dict(path="m_Intensity",kind="float",value=3.5,override=True),
               dict(path="m_BounceIntensity",kind="float",value=.4375,override=True)]
        def state(action="status",**fields):
            if action=="status":
                return {"selection":{"id":"sun","prefab":True},"revision":9}
            idx=fields.get("propertyPage",0)
            return {"inspector":dict(components=rows,detail=dict(key="sun",page=idx,pages=2,properties=[pages[idx]]))}
        self.assertEqual(lab.light_fields(state,"sun"),3.5)
        for field,wrong in [("value",.75),("override",False)]:
            before=pages[1][field]
            pages[1][field]=wrong
            with self.assertRaises(RuntimeError):
                lab.light_fields(state,"sun")
            pages[1][field]=before


if __name__=="__main__":
    unittest.main()
