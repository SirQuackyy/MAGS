"""Unity-side competing edits, history, and save/reopen on the lab only."""
from probe import call
import sys, pathlib, time
p=pathlib.Path(sys.argv[1])
epoch=call(p,'ping',{})['epoch']
def scene(op,**kw): return call(p,'editor_objects',dict(action=op,editorEpoch=epoch,**kw))
def editor(code): return call(p,'eval',dict(code=code,editorEpoch=epoch))['value']
s=scene('snapshot')
assert s['activeScene']=='Assets/North Pier.unity' and not s['dirty']
ids=[r['id'] for r in s['rows'] if r['name']=='Pier Lantern']
assert len(ids)==2
key=ids[0]
def select():
    s=scene('snapshot')
    scene('select',revision=s['revision'],id=key)
    time.sleep(.4)
    return scene('status')
def begin():
    return scene('begin',revision=scene('status')['revision'],id=key)
def commit(b,val):
    return scene('commit',revision=b['revision'],id=key,gesture=b['gesture'],axis=1,field='rotation',value=val)
def persist():
    scene('save',revision=scene('status')['revision'])
    assert not scene('status')['dirty']
    editor('UnityEditor.SceneManagement.EditorSceneManager.OpenScene("Assets/North Pier.unity"); UnityEditor.SceneManagement.EditorSceneManager.OpenScene("Assets/Harbour.unity",UnityEditor.SceneManagement.OpenSceneMode.Additive);return true;')
    time.sleep(.6)
    return select()['selection']
a=select()['selection']
assert a['position'][0]>0 and a['light']==3 and a['rotation'][1]==0
b=begin()
editor('var l=Selection.activeGameObject.GetComponent<Light>();Undo.RecordObject(l,"External light");l.intensity=4;PrefabUtility.RecordPrefabInstancePropertyModifications(l);Undo.FlushUndoRecordObjects();return l.intensity;')
assert scene('status')['selection']['light']==4
try: commit(b,30)
except RuntimeError as e: assert 'Stale' in str(e)
else: raise AssertionError('External edit overwritten')
scene('cancel',gesture=b['gesture'])
editor('Undo.PerformUndo();return true;')
assert select()['selection']['light']==3
commit(begin(),35)
assert editor('var go=Selection.activeGameObject;return go.GetComponent<Collider>()==null && go.transform.localPosition.x>0 && PrefabUtility.GetPropertyModifications(go).Any(m=>m.propertyPath.StartsWith("m_LocalRotation")) && Mathf.Abs(go.transform.parent.GetChild(2).localEulerAngles.y)<.01f;')
editor('Undo.PerformUndo();return true;')
assert select()['selection']['rotation'][1]==0
scene('redo',revision=scene('status')['revision'])
a=persist()
assert a['id']==key and abs(a['rotation'][1]-35)<.01 and not a['dirty']
commit(begin(),0)
assert abs(persist()['rotation'][1])<.01
print('Verified prefab rotation override, distinct sibling, external Light invalidation, Unity Undo, bridge Redo, stable ID after reopen and baseline restoration.')
