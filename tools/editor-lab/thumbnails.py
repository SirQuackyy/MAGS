"""Check read-only Unity asset previews, with a changed-source negative test."""
import hashlib, pathlib, sys, time
from probe import call
lab=pathlib.Path(sys.argv[1]).resolve(strict=True)
assert (lab/'.mags-disposable').is_file()
epoch=call(lab,'ping',{})['epoch']
def state():
    s=call(lab,'editor_objects',dict(action='status',editorEpoch=epoch))
    assert not s['playing'] and s['assetThumbnails']
    return s['selection'],s['dirty'],s['activeScene']
start=state()
for name in ['Amber.mat','Lantern.prefab']:
    p=lab/'Assets'/name
    sha=lambda:hashlib.sha256(p.read_bytes()).hexdigest()
    req=dict(action='thumbnail',editorEpoch=epoch,path='Assets/'+name,sha256='0'*64)
    try:call(lab,'editor_objects',req)
    except Exception as e:assert 'Asset changed' in str(e),str(e)[:100]
    else:raise AssertionError("Stale preview accepted")
    req['sha256']=sha()
    for _ in range(8):
        info=call(lab,'editor_objects',req)
        if not info.get('pending'):break
        time.sleep(.3)
    assert info['sha256']==sha()
    if 'image' in info:
        png=lab/'Library/AgentBridge/thumbs'/info['image']
        assert png.read_bytes()[:8]==b'\x89PNG\r\n\x1a\n'
    print('asset',name,'ready',bool(info.get('image')),'shader',info.get('shader'),'renderers',info.get('renderers'),'colliders',info.get('colliders'))
assert state()==start
