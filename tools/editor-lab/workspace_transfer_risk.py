"""Read-only Transfer preview against staged, working, ignored and untracked local conflicts."""
import hashlib
import json
import re
import subprocess

from workspace_browser import require, require_transfer_input, require_transfer_intervals


def run_risk(git, desktop, destination, root, env, swatch, dirty=False):
    require(root.parent == destination and (root/'.mags-disposable').is_file()
            and (root/'.git/mags-transfer-fixture').is_file() and not (root/'ProjectSettings').exists(),
            'Expected a new offline Workspace fixture')
    (root/'.git/mags-transfer-risk-fixture').touch(exist_ok=False)
    env.update(MAGS_TRANSFER_RISK='1', MAGS_EDITOR='1', MAGS_CHECK_INPUT='workspace', MAGS_EDITOR_LAB=str(root))
    (root/'Assets').mkdir()
    texture = root/'Assets/Map.png'
    metadata = root/'Assets/Map.png.meta'
    deletion = root/'Deleted.txt'
    ignored = root/'Ignored.txt'
    untracked = root/'Untracked.txt'
    texture.write_bytes(swatch((120, 90, 84)))
    metadata.write_text('Fixture import flags')
    deletion.write_text('Instructions for the pier')
    git('add', '.')
    git('commit', '-m', 'Local committed documents')
    git('switch', '-c', 'next')
    texture.write_bytes(swatch((72, 126, 205)))
    git('rm', '--', 'Deleted.txt')
    ignored.write_text('Incoming notes')
    untracked.write_text('Incoming plan')
    git('add', '.')
    git('commit', '-m', 'Incoming removals and additions')
    git('switch', 'pier')
    git('remote', 'add', 'origin', str(destination/'absent.git'))
    git('update-ref', 'refs/remotes/origin/pier', git('rev-parse', 'next').decode().strip())
    git('branch', '--set-upstream-to=origin/pier', 'pier')
    metadata.write_text('Edited import flags')
    deletion.write_text('Locally staged draft')
    git('add', '--', 'Deleted.txt')
    deletion.write_text('Unsaved draft beyond staging')
    (root/'.git/info').mkdir(exist_ok=True)
    (root/'.git/info/exclude').write_text('/Ignored.txt\n/Library/\n')
    if dirty:
        from workspace_transfer_peer import TransferPeer
        peer = TransferPeer(root, env)
    ignored.write_text('Local ignored collision')
    untracked.write_text('Local untracked collision')

    def snapshot():
        return (git('show-ref'), git('ls-files', '-s'), git('status', '--porcelain=v1', '--ignored'),
                {p.relative_to(root): hashlib.sha256(p.read_bytes()).digest() for p in
                 [texture, metadata, deletion, ignored, untracked, root/'.git/info/exclude', root/'.git/index']})

    before = snapshot()
    require(b'!! Ignored.txt' in before[2] and b'?? Untracked.txt' in before[2]
            and b'MM Deleted.txt' in before[2] and b' M Assets/Map.png.meta' in before[2],
            'Missing local risk evidence')
    proof = []
    for i, (path, kinds) in enumerate([
        ('Assets/Map.png', ['image', 'image', 'image']), ('Deleted.txt', ['text', 'text', 'absent']),
        ('Ignored.txt', ['absent', 'absent', 'text']), ('Untracked.txt', ['absent', 'absent', 'text']),
    ]):
        hashes = [None if kind == 'absent' else hashlib.sha256(git('cat-file', 'blob', f'{rev}:{path}')).hexdigest()
                  for kind, rev in zip(kinds, ['HEAD', 'HEAD', 'refs/remotes/origin/pier'])]
        proof.append(dict(index=i, kinds=kinds, sha256=hashes))
    log = destination/'input.log'
    if dirty:
        peer.run(desktop, destination, log, env)
    else:
        with log.open('xb') as output:
            app = subprocess.run([desktop], cwd=destination, env=env, stdout=output, stderr=subprocess.STDOUT, timeout=45)
            require(app.returncode == 0, 'desktop failed')
    require(before == snapshot(), 'Transfer changed files, refs or index')
    require(not any((root/'.git'/name).exists() for name in ('index.lock', 'mags-save.pending', 'mags-resolve.pending'))
            and not list((root/'.git').glob('mags-recovery-*')), 'Unexpected lock, journal or backup')
    verify_risk(log.read_text(), proof, dirty)


def verify_risk(data, proof, dirty=False):
    def observations(prefix):
        return [json.loads(line.removeprefix(prefix)) for line in data.splitlines() if line.startswith(prefix)]

    require_transfer_input(data, risk=True)
    require_transfer_intervals(data, risk=True, dirty=dirty)
    require(observations('MAGS_TRANSFER_DELTA ') == [dict(incoming=4, outgoing=0, deleted=1, modified=1, types=0)],
            'Incoming destructive change total was not shown correctly')
    require(observations('MAGS_TRANSFER_READ ') == proof, 'Preview included local edits or stale blob versions')
    states = ['Dirty', 'Dirty', 'ActiveOnly', 'Unverified'] if dirty else ['Disconnected'] * 4
    scenes = [dict(revision=41+i, dirty=i == 0, selection=i == 1, scope=i != 3) for i in range(4)]
    require(observations('MAGS_TRANSFER_SCENE ') == (scenes if dirty else []),
            'Missing or stale Unity scene evidence')
    expected = [dict(index=i, file=name, pair='Working' if i == 0 else None,
                     operation=False, unity=states[i])
                for i, name in enumerate(['NoReportedChange', 'StagedAndWorking', 'Ignored', 'Untracked'])]
    require(observations('MAGS_TRANSFER_RISK ') == expected,
            'Missing importer, staged, ignored or untracked risk, or unknown Unity state was trusted')
    live = 'true' if dirty else 'false'
    rows = re.findall(r'^MAGS_REPOSITORY key=(\S+) tab=(\w+) view=(\w+) row=(\d+) count=Some\((\d+)\) live=' + live + '$', data, re.M)
    keys = 'ctrl-0 left ctrl-alt-i down ctrl-alt-i down ctrl-alt-i down ctrl-alt-i ctrl-1 ctrl-alt-i'.split()
    require([r[0] for r in rows] == keys and rows[0][1:3] == ('Workspace', 'History')
            and all(r[1:] == ('Workspace', 'Transfer', str(i // 2), '4') for i, r in enumerate(rows[1:9]))
            and all(r[1] == 'Home' for r in rows[-2:]), 'Wrong row, report count or focus')
    require(not any(word in data for word in ['MAGS_RECEIPT', 'MAGS_GIT_COMPARE', 'MAGS_LOCAL_LFS',
            'Edited import flags', 'staged draft', 'Unsaved draft', 'Local ignored', 'Local untracked',
            'Incoming notes', 'Incoming plan', 'Map.png', 'Ignored.txt', 'Deleted.txt']),
            'An unrelated action ran or the input trace leaked project data')
    source = 'synthetic active and additive scene warnings' if dirty else 'Unity disconnected'
    print('PASS four committed previews, deletion, paired metadata, staged and working edits, ignored and untracked collisions, ' + source)
