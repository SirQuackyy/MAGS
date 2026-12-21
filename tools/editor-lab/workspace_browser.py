"""Exercise local Workspace navigation on a new, disconnected Git fixture."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import struct
import zlib


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def require_transfer_input(data, risk=False):
    """Report lost input independently of data integrity, before checking any digests."""
    steps = ('ctrl-0 left ctrl-alt-i down ctrl-alt-i down ctrl-alt-i down ctrl-alt-i ctrl-1 ctrl-alt-i'
             if risk else 'ctrl-0 ctrl-alt-i down right down down down down down up right ctrl-alt-i '
             'down ctrl-alt-i right ctrl-alt-l right ctrl-alt-i down ctrl-alt-i down ctrl-alt-i down '
             'ctrl-alt-i left left ctrl-1 ctrl-alt-i').split()
    guard = re.search(r'^MAGS_TRANSFER_GUARD step=(\d+) key=([a-z0-9-]+) reason=([a-z ]+) activations=(\d+)$',
                      data, re.M)
    if guard:
        n, key, reason, activations = guard.groups()
        raise RuntimeError(f'Workspace replay blocked before step {n} ({key}), {reason}, {activations} activation requests')
    require('MAGS_TRANSFER_GUARD' not in data, 'Unrecognized Workspace input guard')
    keys = re.findall(r'^MAGS_REPOSITORY key=(\S+) ', data, re.M)
    for i, key in enumerate(steps):
        require(i < len(keys) and keys[i] == key,
                f'Workspace input stopped or diverged at step {i} ({key}), {len(keys)} of {len(steps)} keys observed')
    require(len(keys) == len(steps), 'Extra Workspace key observation')


def require_transfer_intervals(data, risk=False, dirty=False):
    # GPUI dispatch and worker ordering can put a result on either side
    # of the post-key sample. It must still arrive inside that exact row.
    lines = data.splitlines()
    markers = [i for i, line in enumerate(lines) if line.startswith('MAGS_REPOSITORY key=')]
    start = 1 if risk else 16
    require(len(markers) == start + (10 if risk else 12), 'Incomplete Workspace intervals')
    kinds = ['MAGS_TRANSFER_READ']
    if risk:
        kinds.insert(0, 'MAGS_TRANSFER_RISK')
    if dirty:
        kinds.insert(0, 'MAGS_TRANSFER_SCENE')
    for i in range(4):
        lo = markers[start + 2*i]
        hi = markers[start + 2*i + 2]
        observed = [line.split(' ', 1)[0] for line in lines[lo+1:hi] if line.startswith('MAGS_TRANSFER_')]
        expected = ['MAGS_TRANSFER_DELTA'] + kinds if risk and i == 0 else kinds
        require(observed == expected, f'Wrong evidence order or stale Transfer result for row {i}')
    outside = lines[:markers[start]+1] + lines[markers[start+8]:]
    require(not any(line.startswith('MAGS_TRANSFER_') for line in outside),
            'Transfer evidence arrived outside the selected row')


def swatch(rgb):
    """Create a tiny deterministic PNG texture for the index conflict."""
    def chunk(kind, payload):
        return (struct.pack('>I', len(payload)) + kind + payload +
                struct.pack('>I', zlib.crc32(kind + payload)))
    width, height = 144, 64
    scanlines = bytearray()
    for y in range(height):
        scanlines.append(0)
        for x in range(width):
            light = (0.42 + (height-y) / 150 + (x // 12 % 2) * 0.12)
            scanlines.extend(int(c * light) for c in rgb)
    return (bytes.fromhex('89504E470D0A1A0A') +
            chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)) +
            chunk(b'IDAT', zlib.compress(scanlines)) + chunk(b'IEND', b''))


def run(desktop, destination, transfer=False, risk=False, dirty=False):
    require(not dirty or risk, '--dirty requires --risk')
    desktop = desktop.resolve(strict=True)
    destination = destination.resolve()
    destination.mkdir(mode=0o700)
    root = destination/'WorkspaceLab'
    root.mkdir()
    (destination/'home').mkdir()
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(('GIT_', 'MAGS_'))}
    env.update(HOME=str(destination/'home'), XDG_CONFIG_HOME=str(destination/'home'),
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull,
               GIT_AUTHOR_NAME='Studio Lab', GIT_AUTHOR_EMAIL='lab@example.invalid',
               GIT_COMMITTER_NAME='Studio Lab', GIT_COMMITTER_EMAIL='lab@example.invalid',
               GIT_TERMINAL_PROMPT='0', GIT_OPTIONAL_LOCKS='0', GIT_ALLOW_PROTOCOL='')

    def git(*args, expected=0):
        result = subprocess.run(['git', '-c', 'core.hooksPath='+os.devnull, *args],
                                env=env, cwd=root, capture_output=True, timeout=20)
        require(result.returncode == expected, 'unexpected Git result for ' + args[0])
        return result.stdout

    git('init', '-b', 'pier')
    (root/'.mags-disposable').touch()
    if transfer or risk:
        (root/'.git/mags-transfer-fixture').touch()
        env.update(MAGS_TRANSFER_COMPARE='1', MAGS_DISABLE_STREAM='1', MAGS_CHECK_DRAW='1')
    if risk:
        from workspace_transfer_risk import run_risk
        return run_risk(git, desktop, destination, root, env, swatch, dirty)
    note = root/'Lighting.txt'
    texture = root/'Wood.png'
    texture.write_bytes(swatch((196, 167, 130)))
    note.write_text('Pier lighting\nTime of day = Morning')
    content = b'local test model'
    oid = hashlib.sha256(content).hexdigest()
    cache = root/'.git/lfs/objects'/oid[:2]/oid[2:4]/oid
    cache.parent.mkdir(parents=True)
    cache.write_bytes(content)
    (root/'Model.pointer').write_text('version https://git-lfs.github.com/spec/v1\n'
                                      f'oid sha256:{oid}\nsize {len(content)}\n')
    git('add', '.')
    git('commit', '-m', 'Add the pier study')
    git('switch', '-c', 'evening')
    texture.write_bytes(swatch((139, 122, 212)))
    note.write_text('Pier lighting\nTime of day = Evening')
    git('commit', '-am', 'Set the sun lower')
    git('switch', 'pier')
    texture.write_bytes(swatch((245, 187, 104)))
    note.write_text('Pier lighting\nTime of day = Noon')
    git('commit', '-am', 'Try midday light')
    # Only a cached tracking reference. No live remote or network access.
    git('remote', 'add', 'origin', str(destination/'absent.git'))
    git('update-ref', 'refs/remotes/origin/pier', git('rev-parse','evening').decode().strip())
    git('branch', '--set-upstream-to=origin/pier', 'pier')
    git('merge', '--no-edit', 'evening', expected=1)
    require(len(git('ls-files', '-u').splitlines()) == 6, 'need both three-way conflicts')
    for i in range(6):
        (root/f'Draft {i}.txt').write_text('Local draft\n')
    git('add', 'Draft 0.txt')
    (root/'Draft 0.txt').write_text('Updated after staging\n')

    def snapshot():
        return (git('rev-parse', 'HEAD', 'refs/remotes/origin/pier'), git('ls-files', '-s'),
                git('status', '--porcelain=v1'),
                {p.relative_to(root): hashlib.sha256(p.read_bytes()).digest() for p in
                 [cache, texture, root/'.git/index', root/'.git/MERGE_HEAD', *root.glob('*.txt'), root/'Model.pointer']})

    before = snapshot()
    env.update(MAGS_EDITOR='1', MAGS_CHECK_INPUT='workspace', MAGS_EDITOR_LAB=str(root))
    log = destination/'input.log'
    with log.open('xb') as output:
        with subprocess.Popen([desktop], env=env, stdout=output, stderr=subprocess.STDOUT) as app:
            (destination/'pid').write_text(str(app.pid))
            try:
                app.wait(timeout=45)
            except subprocess.TimeoutExpired:
                app.terminate()
                raise
            require(app.returncode == 0, 'desktop failed')
    require(before == snapshot(), 'workspace browsing changed project or index')
    data = log.read_text()
    rows = re.findall(r'^MAGS_REPOSITORY key=(\S+) tab=(\w+) view=(\w+) row=(\d+) count=Some\((\d+)\) live=false$', data, re.M)
    expected = [('History', 0, 2), ('History', 0, 2), ('History', 1, 2), ('Changes', 0, 8),
                *[('Changes', i, 8) for i in [1,2,3,4,5,4]],
                *[('Conflicts', i, 2) for i in [0,0,1,1]],
                ('LFS', 0, 1), ('LFS', 0, 1), ('Transfer', 0, 4), ('Transfer', 1, 4),
                ('LFS', 0, 1), ('Conflicts', 0, 2)]
    if transfer:
        require_transfer_input(data)
        require_transfer_intervals(data)
        start = expected.index(('Transfer', 0, 4))
        expected[start:start+2] = [('Transfer', i, 4) for i in range(4) for _ in range(2)]
        shared = git('merge-base', 'HEAD', 'refs/remotes/origin/pier').decode().strip()
        revisions = (shared, 'HEAD', 'refs/remotes/origin/pier')
        proof = []
        for i, name in enumerate(['Lighting.txt', 'Wood.png'] * 2):
            hashes = [hashlib.sha256(git('cat-file', 'blob', f'{rev}:{name}')).hexdigest()
                      for rev in revisions]
            require(len(set(hashes)) == 3, 'The committed versions must all differ')
            proof.append(dict(index=i, kinds=['text' if i % 2 == 0 else 'image'] * 3, sha256=hashes))
        seen = [json.loads(line.removeprefix('MAGS_TRANSFER_READ ')) for line in data.splitlines()
                if line.startswith('MAGS_TRANSFER_READ ')]
        require(seen == proof, 'Wrong branch version, missing object, extra comparison or stale receipt')
        require(not list((root / '.git').glob('mags-recovery-*')), 'Commit previews created private copies')
        print('Transfer evidence matched 12 Git blob digests across four incoming and outgoing file rows.')
    require([(v,int(i),int(n)) for _,tab,v,i,n in rows if tab=='Workspace']==expected,
            'unexpected view, count, selection or double dispatch')
    require(len(rows)==len(expected)+2 and all(row[1]=='Home' for row in rows[-2:]), 'Scene return failed')
    require(re.findall(r'^MAGS_LOCAL_LFS (\w+)$', data, re.M)==['Matched'], 'cache receipt missing or repeated')
    require(re.findall(r'^MAGS_GIT_COMPARE (\S+) offset=0$', data, re.M) ==
            ['text/text/text', 'image/image/image'], 'compare missing or repeated')
    require('Time of day' not in data, 'conflict contents logged')
    require('MAGS_RECEIPT' not in data, 'unexpected Unity action')
    print('Local Workspace passed. Keyboard, paging, text and texture comparisons, wrong focus, LFS, return to Scene and unchanged files verified.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('desktop', type=Path)
    parser.add_argument('evidence', type=Path)
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument('--transfer', action='store_true', help='Compare committed versions from Transfer')
    scenario.add_argument('--risk', action='store_true', help='Check incoming conflicts with ignored and local files')
    parser.add_argument('--dirty', action='store_true', help='Require a scripted status peer for --risk')
    args = parser.parse_args()
    if args.dirty and not args.risk:
        parser.error('--dirty requires --risk')
    run(args.desktop, args.evidence, args.transfer, args.risk, args.dirty)
