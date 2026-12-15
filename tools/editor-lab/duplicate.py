"""Check the actual hierarchy and dirty state after a single duplicate and Undo."""
from probe import call
from pathlib import Path
import sys, time
p=Path(sys.argv[1])
epoch=call(p,'ping',{})['epoch']
def act(action,**kw):
    return call(p,'editor_objects',dict(action=action,editorEpoch=epoch,**kw))
s=act('snapshot')
assert s['activeScene']=='Assets/North Pier.unity' and not s['playing'] and not s['dirty']
before=[row['id'] for row in s['rows']]
assert len(before)==47 and s['rows'][3]['name']=='Pier Lantern'
target=before[3]
act('select',id=target,revision=s['revision'])
time.sleep(.4)
copy=act('duplicate',id=target,revision=act('status')['revision'])['selection']
assert copy['id'] not in before and copy['prefab']
time.sleep(.6)
s=act('snapshot')
print('after duplicate',len(s['rows']),s['dirty'],s['selection']['name'])
assert len(s['rows'])==54 and s['dirty']
act('undo',revision=s['revision'])
time.sleep(.6)
s=act('snapshot')
print('after Undo',len(s['rows']),s['dirty'],s.get('selection'))
assert [row['id'] for row in s['rows']]==before and not s['dirty']
print('Verified one duplicate and one Undo restored all saved IDs and dirtiness')
