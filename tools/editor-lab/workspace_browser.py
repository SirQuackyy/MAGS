"""Exercise local Workspace navigation on a new, disconnected Git fixture."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(desktop, destination):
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
               GIT_TERMINAL_PROMPT='0', GIT_OPTIONAL_LOCKS='0')

    def git(*args, expected=0):
        result = subprocess.run(['git', '-c', 'core.hooksPath='+os.devnull, *args],
                                env=env, cwd=root, capture_output=True, timeout=20)
        require(result.returncode == expected, 'unexpected Git result for ' + args[0])
        return result.stdout

    git('init', '-b', 'pier')
    (root/'.mags-disposable').touch()
    note = root/'Lighting.txt'
    note.write_text('Morning\n')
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
    note.write_text('Evening\n')
    git('commit', '-am', 'Set the sun lower')
    git('switch', 'pier')
    note.write_text('Noon\n')
    git('commit', '-am', 'Try midday light')
    git('merge', '--no-edit', 'evening', expected=1)
    require(len(git('ls-files', '-u').splitlines()) == 3, 'need a three-way conflict')
    for i in range(6):
        (root/f'Draft {i}.txt').write_text('Local draft\n')
    git('add', 'Draft 0.txt')
    (root/'Draft 0.txt').write_text('Updated after staging\n')

    def snapshot():
        return (git('rev-parse', 'HEAD'), git('ls-files', '-s'), git('status', '--porcelain=v1'),
                {p.relative_to(root): hashlib.sha256(p.read_bytes()).digest() for p in
                 [cache, root/'.git/index', root/'.git/MERGE_HEAD', *root.glob('*.txt'), root/'Model.pointer']})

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
    expected = [('History', 0, 2), ('History', 1, 2), ('Changes', 0, 7),
                *[('Changes', i, 7) for i in [1,2,3,4,5,4]],
                ('Conflicts', 0, 1), ('LFS', 0, 1), ('LFS', 0, 1), ('Conflicts', 0, 1)]
    require([(v,int(i),int(n)) for _,tab,v,i,n in rows if tab=='Workspace']==expected,
            'unexpected view, count, selection or double dispatch')
    require(len(rows)==len(expected)+1 and rows[-1][1]=='Home', 'Scene return failed')
    require(re.findall(r'^MAGS_LOCAL_LFS (\w+)$', data, re.M)==['Matched'], 'cache receipt missing or repeated')
    require('MAGS_RECEIPT' not in data, 'unexpected Unity action')
    print('Local Workspace passed. Keyboard, paging, conflict, LFS, return to Scene and unchanged files verified.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('desktop', type=Path)
    parser.add_argument('evidence', type=Path)
    args = parser.parse_args()
    run(args.desktop, args.evidence)
