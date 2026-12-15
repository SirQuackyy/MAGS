"""Lose the commit response. Resolve the result from Unity without replay."""
from probe import call
from pathlib import Path
import sys, time
root=Path(sys.argv[1])
epoch=call(root,'ping',{})['epoch']
def scene(action,drop=False,**kw):
    return call(root,'editor_objects',dict(editorEpoch=epoch,action=action,**kw),lose_reply=drop)
state=scene('snapshot')
assert state['activeScene']=='Assets/North Pier.unity' and not state['playing'] and not state['dirty']
target=state['rows'][3]
assert target['name']=='Pier Lantern'
key=target['id']
scene('select',id=key,revision=state['revision'])
time.sleep(.4)
original=scene('status')
assert original['selection']['id']==key and original['selection']['rotation'][1]==0
gesture=scene('begin',id=key,revision=original['revision'])
try:
    scene('commit',True,gesture=gesture['gesture'],id=key,revision=gesture['revision'],field='rotation',axis=1,value=17)
except TimeoutError as error:
    print('acknowledgement lost',error)
else:
    raise AssertionError("probe did not drop reply")
assert call(root,'ping',{})['epoch']==epoch
observed=scene('snapshot')
assert observed['selection']['id']==key and observed['dirty'] and observed['revision']>original['revision']
assert abs(observed['selection']['rotation'][1]-17)<.01
print('reconciled one committed edit by ID and revision without retry')
undo=scene('undo',revision=observed['revision'])
assert undo['selection']['id']==key and undo['selection']['rotation'][1]==0 and not undo['dirty']
print('single Undo restored original state')
