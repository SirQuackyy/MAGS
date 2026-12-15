"""Round-trip a disposable, saved non-collider prefab. No real games."""
from probe import call
import sys, pathlib, time
p = pathlib.Path(sys.argv[1])
epoch = call(p,'ping',{})['epoch']
def act(op,**kw): return call(p,'editor_objects',dict(action=op,editorEpoch=epoch,**kw))
s=act('snapshot')
assert s['activeScene']=='Assets/North Pier.unity' and not s['dirty']
l=[r for r in s['rows'] if r['name']=='Pier Lantern']
assert len(l)==2 and l[0]['id']!=l[1]['id']
id=l[0]['id']
a=act('select',revision=s['revision'],id=id)
time.sleep(.35)
a=act('status')
assert a['selection']['id']==id and a['selection']['prefab']
y=a['selection']['rotation'][1]
def begin(a): return act('begin',revision=a['revision'],id=id)
def commit(b): return act('commit',revision=b['revision'],gesture=b['gesture'],id=id,axis=1,field='rotation',value=y+25)
b=begin(a)
c=act('cancel',gesture=b['gesture'])
assert c['selection']==a['selection']
b=begin(c)
d=commit(b)
assert abs(d['selection']['rotation'][1]-y-25)<.01 and d['selection']['dirty']
try: commit(b)
except RuntimeError as err: assert 'Stale' in str(err) or 'consumed' in str(err)
else: raise AssertionError('duplicate commit accepted')
def op(name): return act(name,revision=act('status')['revision'])
assert abs(op('undo')['selection']['rotation'][1]-y)<.01
assert abs(op('redo')['selection']['rotation'][1]-y-25)<.01
assert abs(op('undo')['selection']['rotation'][1]-y)<.01
print('verified duplicate identities, cancel, single commit, stale rejection, real Undo/Redo/Undo')
