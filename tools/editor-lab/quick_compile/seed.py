"""Create or seal the fixed local compiler probe. This script never launches Unity."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import stat
import subprocess

APP = Path('/Applications/Unity/Hub/Editor/6000.5.10f1-arm64/Unity.app')
EDITOR = APP / 'Contents/MacOS/Unity'
EDITOR_SHA = '0befd8a598b51a3ffa4c8cdc3162e6477c6c73c658b4e4a1c924632ffbb4de82'
VERSION = '6000.5.10f1 (3bd4f66ad299)'
FENCE = '.mags-quick-compile-network-fence'
TAG = b'mags-disposable-quick-compile-v1'
CODE = 'Assets/_Project/Scripts/A.cs'
BRIDGE = 'Packages/com.studio.agentbridge/package.json'
SEED = {
    CODE: b'class A {}\n',
    BRIDGE: b'{"name":"com.studio.agentbridge","version":"0.0.1","displayName":"Inert compile fixture"}\n',
    'Packages/manifest.json': b'{"dependencies":{}}\n',
    'ProjectSettings/ProjectVersion.txt': f'm_EditorVersion: 6000.5.10f1\nm_EditorVersionWithRevision: {VERSION}\n'.encode(),
    'ProjectSettings/MagsQuickCompile.test': TAG,
}
PACKAGE_META = BRIDGE + '.meta'
IMPORT_HEADER = b'fileFormatVersion: 2\nguid: '
IMPORT_BODY = (b'\nPackageManifestImporter:\n  externalObjects: {}\n  userData: \n'
               b'  assetBundleName: \n  assetBundleVariant: \n')
METAS = {PACKAGE_META,'Assets/_Project.meta', 'Assets/_Project/Scripts.meta', CODE + '.meta'}
LOCK = 'Packages/packages-lock.json'
SETTINGS = set('''AudioManager ClusterInputManager DynamicsManager EditorBuildSettings EditorSettings
GraphicsSettings InputManager MemorySettings MultiplayerManager NavMeshAreas PackageManagerSettings
Physics2DSettings PhysicsCoreProjectSettings2D PresetManager ProjectAuditorSettings ProjectSettings
QualitySettings TagManager TimeManager UnityConnectSettings VFXManager VersionControlSettings'''.split())
OPTIONAL = {f'ProjectSettings/{s}.asset' for s in SETTINGS} | {LOCK, 'ProjectSettings/SceneTemplateSettings.json'}
ALLOWED_DIRS = {'Assets/_Project','Assets/_Project/Scripts','Packages/com.studio.agentbridge'}
ROOTS = {'Assets', 'Packages', 'ProjectSettings'}
IGNORED = {'Library', 'Logs', 'Temp', 'UserSettings', 'obj'}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(b):
    return hashlib.sha256(b).hexdigest()


def read(p, limit=4 << 20):
    st = p.lstat()
    require(stat.S_ISREG(st.st_mode) and st.st_nlink == 1 and st.st_size <= limit, 'Unsafe input file')
    with os.fdopen(os.open(p, os.O_RDONLY | os.O_NOFOLLOW), 'rb') as stream:
        require(os.path.samestat(st, os.fstat(stream.fileno())), 'Replaced input')
        data = stream.read(limit + 1)
    require(len(data) == st.st_size, 'Input changed while reading')
    return data


def write_new(p, body):
    with p.open('xb') as out:
        out.write(body)


def check_editor():
    require(EDITOR.resolve(strict=True) == EDITOR, 'Wrong Editor installation')
    plist = plistlib.loads(read(APP / 'Contents/Info.plist'))
    require(plist['CFBundleShortVersionString'] == 'Unity version 6000.5.10f1'
            and plist['CFBundleIdentifier'] == 'com.unity3d.UnityEditor5.x', 'Wrong Editor version')
    require(subprocess.check_output(['/usr/bin/lipo','-archs',EDITOR]).strip() == b'arm64', 'Wrong architecture')
    subprocess.run(['/usr/bin/codesign','--verify','--strict',APP], check=True)
    with EDITOR.open('rb') as f:
        require(hashlib.file_digest(f, 'sha256').hexdigest() == EDITOR_SHA, 'Editor binary changed')


def location(path):
    require(path.is_absolute() and path.name == 'QuickCompile' and path.resolve() == path,
            'Choose a new canonical absolute path ending in QuickCompile')
    require(path.parent.is_dir(), 'Missing parent')
    for parent in [path, *path.parents]:
        for item in ['.git', 'ProjectSettings/ProjectVersion.txt']:
            require(not os.path.lexists(parent / item), 'Refusing a game or repository')
    return path / 'Lab'


def prepare(path):
    lab = location(path)
    path.mkdir(mode=0o700, exist_ok=False)
    lab.mkdir(mode=0o700)
    write_new(path / FENCE, TAG)
    write_new(lab / '.mags-disposable', b'')
    for name, data in SEED.items():
        (lab / name).parent.mkdir(parents=True, exist_ok=True)
        write_new(lab / name, data)


def inputs(path):
    lab = location(path)
    require(lab.resolve(strict=True) == lab and not os.path.lexists(lab / 'Temp/UnityLockfile'),
            'Lab must be closed and local')
    require(read(path / FENCE) == TAG and read(lab / '.mags-disposable') == b'', 'Wrong fixture')
    for child in lab.iterdir():
        if child.name == '.mags-disposable':
            continue
        require(child.name in ROOTS | IGNORED and stat.S_ISDIR(child.lstat().st_mode),
                'Unexpected entry in Lab')
    result = {}
    def visit(folder):
        for child in folder.iterdir():
            name = child.relative_to(lab).as_posix()
            if stat.S_ISDIR(child.lstat().st_mode):
                require(name in ALLOWED_DIRS, 'Unexpected input directory')
                visit(child)
                continue
            require(name in SEED or name in OPTIONAL or name in METAS, 'Unexpected project input')
            data = read(child)
            require(data and (name not in SEED or data == SEED[name]), 'Changed fixed fixture input')
            if name == PACKAGE_META:
                require(re.fullmatch(re.escape(IMPORT_HEADER) + b'[0-9a-f]{32}' + re.escape(IMPORT_BODY), data),
                        'Unexpected embedded package importer')
            if name == LOCK:
                deps = json.loads(data)['dependencies']
                require(isinstance(deps, dict), 'Invalid package lock')
                for package, item in deps.items():
                    require(package == 'com.studio.agentbridge' and item['source'] == 'embedded'
                            and item['version'] == 'file:com.studio.agentbridge' and not item['dependencies'],
                            'Unexpected dependency')
            result[name] = digest(data)
    for root in ROOTS:
        visit(lab / root)
    require(set(SEED) | METAS | {'ProjectSettings/ProjectSettings.asset'} <= result.keys(),
            'Missing fixture inputs after bootstrap')
    return result


def seal(path):
    files = inputs(path)
    log = read(path / 'bootstrap.log', 32 << 20).decode(errors='replace')
    require(VERSION in log and str(EDITOR) in log and str(path / 'Lab') in log
            and '-batchmode' in log and '-quit' in log and '-nographics' in log
            and any('Csc ' in s and '/Assembly-CSharp.dll' in s for s in log.splitlines())
            and 'error CS' not in log and 'Scripts have compiler errors' not in log
            and (path / 'Lab/Library/ScriptAssemblies/Assembly-CSharp.dll').is_file(),
            'Require successful compilation of the exact seed')
    require(read(path / 'bootstrap.exit') == b'0\n', 'Bootstrap did not finish cleanly')
    data = json.dumps({'editor':EDITOR_SHA, 'files':files}, sort_keys=True, separators=(',', ':')).encode()
    require(files == inputs(path), 'Inputs changed during seal')
    write_new(path / 'seed.json', data)
    return digest(data)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=('prepare','seal','verify'))
    parser.add_argument('path',type=Path)
    args = parser.parse_args()
    location(args.path)
    check_editor()
    if args.action == 'prepare':
        prepare(args.path)
        print('Created a new marked Lab. The Editor has not been launched.')
    elif args.action == 'seal':
        print(seal(args.path))
    else:
        data = read(args.path / 'seed.json')
        require(json.loads(data) == {'editor':EDITOR_SHA, 'files':inputs(args.path)}, 'Seal mismatch')
        print(digest(data))
