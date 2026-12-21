"""Swap only the known Bridge delta in the marked disposable lab.

Used to validate runtime compatibility. This is not an installer or a recipe for
upgrading a user's project. Never write an unrecognised file or a package link.
"""
from pathlib import Path
import argparse, hashlib, json, os, subprocess, time
from probe import call
parser=argparse.ArgumentParser()
parser.add_argument('project', type=Path)
parser.add_argument('version', choices=['original','preview'])
args=parser.parse_args()
root=args.project.resolve(strict=True)
assert (root/'.mags-disposable').is_file() and root.name=='Lab'
pkg=root/'Packages/com.studio.agentbridge'
assert pkg.resolve()==pkg and pkg.is_dir()
source=Path('crates/studio-templates/bundle/Packages/com.studio.agentbridge')
base='7df7a9cfdf33e9c59448faa363b60816c11bc535'
files=['package.json','CHANGELOG.md','Editor/Core/Bridge.cs']+[
    'Editor/Commands/'+name+'.cs' for name in ['EditorAssets','EditorKeys','EditorObjects','EditorPreviewClock','EditorTransformPreview','ViewportCommand','EvalCommand','SceneGraphCommand',
        'MaterialLibraryCommands','PhysicsFxCommands','RigSetupCommand']]
# Fail closed if a future update adds another changed script to the package.
changed = set(subprocess.check_output(['git','diff','--name-only',base,'--',str(source)],text=True).splitlines())
assert changed=={str(source/name) for name in files}, 'Update the fixture allowlist before migration'
ping=call(root,'ping',{})
assert not call(root,'play_mode',{'action':'status'})['isPlaying']
if 'editor_objects' in ping['commands']:
    state=call(root,'editor_objects',{'action':'status','editorEpoch':ping['epoch']})
    assert state['activeScene']=='Assets/North Pier.unity' and not state['dirty']
changes=[]
for rel in files:
    path=pkg/rel
    assert path.resolve()==path
    preview=(source/rel).read_bytes()
    result=subprocess.run(['git','show',base+':'+str(source/rel)],capture_output=True)
    if result.returncode and path.name not in ('EditorAssets.cs','ViewportCommand.cs','EditorObjects.cs','EditorKeys.cs','EditorPreviewClock.cs','EditorTransformPreview.cs'):
        raise RuntimeError('Missing base file '+rel)
    original=result.stdout if result.returncode==0 else None
    current=path.read_bytes() if path.is_file() else None
    known_preview = preview.replace(b'"0.11.0-preview.1"', b'"0.10.1"') if rel=='Editor/Core/Bridge.cs' else preview
    allowed = [original, preview, known_preview]
    for revision in (
        '7906c3e4836877825139a6e9ae7ec1f1401a303d', '9e2049ada5bd8facacf9dd636bb91da8b5c4d3fd',
        '621d6616fa92f51a7d222d0dcf273c3153715db4', '05b768b3ee777101079b9cc271287aa90e07c354',
        'bacec5a7270b44435cd3a88461bc093394156c43',
    ):
        old = subprocess.run(['git', 'show', revision+':'+str(source / rel)], capture_output=True)
        if old.returncode == 0:
            allowed.append(old.stdout)
    if current not in allowed:
        raise RuntimeError('Unrecognised file, stopping before writes: '+rel)
    new=original if args.version=='original' else preview
    if new!=current:
        changes.append((path,new))
# Park Unity-generated metadata for preview-only scripts. Otherwise the legacy
# refresh sees orphaned metadata and Unity may regenerate a different script ID.
park = root / 'Library/BridgeMigration'
assert park.resolve() == park
metadata = {}
for path, new in changes:
    meta = path.with_suffix(path.suffix + '.meta')
    saved = park / meta.name
    assert meta.resolve() == meta and saved.resolve() == saved
    if new is None:
        assert not saved.exists() and (not meta.exists() or meta.is_file())
    elif saved.exists():
        assert saved.is_file() and not meta.exists() and not path.exists()
    metadata[path] = (meta, saved)
for path,new in changes:
    meta, saved = metadata[path]
    if new is None:
        if meta.exists():
            park.mkdir(exist_ok=True)
            meta.rename(saved)
        path.unlink()
    else:
        path.write_bytes(new)
        if saved.exists():
            saved.rename(meta)
    print(path.name,hashlib.sha256(new).hexdigest() if new else 'absent')
for path,new in changes:
    assert (path.read_bytes() if path.is_file() else None)==new
result=call(root,'compile',{},90)
print('compiled',result['succeeded'],'errors',len(result['errors']),'warnings',len(result['warnings']))
assert result['succeeded']
time.sleep(2)
ping=call(root,'ping',{})
want=args.version=='preview'
assert ('editor_objects' in ping['commands'])==want
assert ('viewport_open' in ping['commands'])==want
assert set(['scene_graph','play_mode','screenshot','console','run_tests']).issubset(ping['commands'])
assert ping.get('protocol',1)==1
print('Verified',args.version,len(ping['commands']),'commands',bool(ping.get('epoch')))
