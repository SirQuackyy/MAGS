"""Exercise a real child creation, stale reference rejection and a light Undo."""
from probe import call
from pathlib import Path
import sys,time
p=Path(sys.argv[1]).resolve(strict=True)
assert (p/'.mags-disposable').is_file()
epoch=call(p,'ping',{})['epoch']
def act(action,**kw):
    return call(p,'editor_objects',dict(action=action,editorEpoch=epoch,**kw))
def status():return act('status')
def select(obj):
    s=act('select',id=obj,revision=status()['revision'])
    time.sleep(.25)
    assert s['selection']['id']==obj
    return status()
before=act('snapshot')
assert not before['dirty'] and not before['playing'] and before['activeScene']=='Assets/North Pier.unity'
rows=before['rows']
assert len(rows)==47 and rows[3]['name']=='Pier Lantern'
ids=[r['id'] for r in rows]
def restore(s):
    assert s['dirty']
    time.sleep(.25)
    act('undo',revision=status()['revision'])
    time.sleep(.55)
    after=act('snapshot')
    assert not after['dirty'] and ids==[r['id'] for r in after['rows']]
s=select(ids[3])
clip=s['selection']
s=select(ids[2])
try:act('paste',source=clip['id'],scene=clip['scene'],parent=clip['parent'],id=ids[2],revision=s['revision'])
except RuntimeError as e:assert 'sibling' in str(e)
else:raise AssertionError('invalid parent accepted')
assert not status()['dirty']
s=act('createChild',id=ids[2],revision=status()['revision'])
assert s['selection']['parent']==ids[2] and s['selection']['id'] not in ids
restore(s)
print('parent mismatch rejected, new child and one Undo restored 47 saved IDs')
for r in rows[3:4]:
    s=select(r['id'])
    light=s['selection']['light']
    if light is not None:
        g=act('begin',id=r['id'],revision=s['revision'])
        s=act('commit',gesture=g['gesture'],id=r['id'],field='light',axis=0,value=light+0.75,revision=g['revision'])
        assert abs(s['selection']['light']-light-.75)<.001
        restore(s)
        assert select(r['id'])['selection']['light']==light
        print('light',light,'to',light+.75,'to',light,'clean scene')
        break
else:raise AssertionError('no light')
select(ids[3])
