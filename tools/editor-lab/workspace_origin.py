"""Check the real Transfer preview against a fresh, private bare sibling.

Usage: python3 -Bu tools/editor-lab/workspace_origin.py DEBUG_DESKTOP FRESH_DIR [--refresh] [--impact] [--pull | --push] [--stale | --blocked conflict|lock | --fork]
Each commit is created independently with Git plumbing. Neither the fixture nor
the desktop runs a Git transport, fetch, checkout or push.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import re
import subprocess


def need(ok, why):
    if not ok:
        raise ValueError(why)


BLOCKED = {
    "conflict": ("Conflicts", "Git has unresolved files. Review Conflicts, then refresh the local branch."),
    "lock": ("Busy", "Git is busy or recovery is pending. Inspect the operation before checking again."),
}


def verify(data, base, first, last, origin, refresh=False, impact=False, pull_project=None, push_project=None, stale=False, blocked=None, fork=None, tracking=False):
    need(len({base, first, last}) == 3 and all(len(v) == 40 for v in (base, first, last))
         and len(origin) == 64, 'Invalid fixture identities')
    need(not (pull_project and push_project) and (not stale or (push_project and not refresh)),
         "Conflicting transfer preview modes")
    need(not tracking or fork is not None, 'Tracking requires a fork')
    if fork is not None:
        need(push_project and not (blocked or stale or refresh) and re.fullmatch('[a-f0-9]{40}',fork)
             and fork not in (base,first,last), 'Independent divergent Push proof required')
    if blocked is not None:
        need(blocked in BLOCKED and push_project and not refresh and not stale, "Independent blocked Push required")
    if push_project is not None:
        need(impact and re.fullmatch('[a-f0-9]{64}', push_project), "Invalid project identity or missing Push proof")
    if pull_project is not None:
        need(impact and re.fullmatch('[a-f0-9]{64}', pull_project), 'Invalid project identity or missing Pull proof')
    lines = [line for line in data.splitlines() if line.startswith('MAGS_ORIGIN_')]
    need(len(lines) == (12 if refresh or stale else 10 if tracking else 8) and all(line.startswith('MAGS_ORIGIN_INPUT ') for line in lines),
         'Incomplete or failed origin replay')
    rows = [json.loads(line.split(' ', 1)[1]) for line in lines]
    initial = dict(branch='pier', local=base, cached=base, origin=origin, tip=None,
                   ahead=None, recent=None, summary=None)
    observed = dict(initial, tip=last, ahead=2, recent=[[last, 'Beacon'], [first, 'Ferry']],
                    summary='2 new commits at origin')
    if pull_project is not None:
        initial["cached"] = last
        observed.update(cached=last, ahead=0, recent=[], summary="Origin matched the cached ref")
    if push_project is not None:
        initial["local"] = last
        observed.update(local=last, tip=base, ahead=0, recent=[], summary="Origin matched the cached ref")
    if impact:
        def blob(data):
            return hashlib.sha1(b"blob " + str(len(data)).encode() + b"\0" + data).hexdigest()
        initial["net"] = None
        observed["net"] = dict(title="Modified    Beacon.txt", count=1, cachedTransfer=False,
                                before=[0o100644, blob(b"Pier")], after=[0o100644, blob(b"Beacon")],
                                evidence="File — staged and working edits at risk", warn=True)
    if pull_project is not None:
        observed["net"].update(cachedTransfer=True, pull=dict(
            project=pull_project, branch="pier", local=base, origin=last,
            commits=2, deleted=0, risks=1, cachedDelta=False))
    if push_project is not None:
        observed["net"].update(cachedTransfer=True, evidence="File — staged and working edits excluded",
                              push=dict(project=push_project, branch="pier", local=last, origin=base,
                                        commits=2, deleted=0, risks=1, cachedDelta=False))
    if fork is not None:
        observed.update(tip=fork, ahead=1, recent=[[fork, "Other beacon"]], summary="1 new commit at origin")
        observed["net"] = dict(title="Different edits   ·   Beacon.txt", count=1, base=base,
                               before=[0o100644, blob(b"Pier")], local=[0o100644, blob(b"Beacon")],
                               origin=[0o100644, blob(b"Other beacon")], localCommits=2, originCommits=1,
                               evidence="Local modified   ·   Origin modified", warn=True, uncommitted=True)
    expected = [('ctrl-0', None), ('left', None), ('preview', initial), ('recheck', observed),
                ('receipt', observed), ('right', None), ('left', None), ('return', initial)]
    if tracking:
        tracking_view = dict(observed, net=dict(title="Modified    Beacon.txt",
            before=[0o100644,blob(b"Pier")],after=[0o100644,blob(b"Other beacon")],
            commits=1,count=1,summary="Tracking history   ·   +1   ·   1 changed   ·   0 removed",
            **{"from":base,"to":fork}))
        expected[5:5] = [("tracking",tracking_view),("back",observed)]
    if blocked:
        issue, message = BLOCKED[blocked]
        observed = dict(initial, recover=True, net=dict(issue=issue, message=message, project=push_project))
        expected[3:5] = [("blocked", observed), ("refreshed", initial)]
    if refresh:
        expected[5:5] = [('refresh', observed), ('refreshed', initial), ('preview', initial), ('updated', observed)]
    if stale:
        expected[5:5] = [("recover", dict(initial, recover=True)), ("refreshed", initial),
                         ("preview", initial), ("updated", observed)]
    for row, (step, proof) in zip(rows, expected):
        need(json.dumps(row, sort_keys=True) == json.dumps(dict(step=step, proof=proof), sort_keys=True),
             f'Unexpected input, branch, stale proof or missing commit at {step}')
    return observed


def manifest(root):
    ans = {}
    for path in root.rglob('*'):
        need(not path.is_symlink(), 'Unexpected link in an isolated Git fixture')
        if path.is_file():
            stat = path.stat()
            need(stat.st_size <= 1024*1024 and len(ans) < 2048, 'Unexpected fixture growth')
            ans[str(path.relative_to(root))] = (hashlib.sha256(path.read_bytes()).hexdigest(),
                stat.st_dev, stat.st_ino, stat.st_mode, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns)
    return ans


def fixture(out, pull=False, push=False, blocked=None, fork=False):
    need(not fork or (push and not blocked), 'Divergence requires an independent Push review')
    need(blocked is None or (blocked in BLOCKED and push), "Blocked fixture requires Push")
    need(not (push and pull), "Separate Pull and Push fixtures required")
    out = out.resolve()
    out.mkdir(mode=0o700)
    home, root, bare = out/'home', out/'Workspace', out/'origin.git'
    for directory in (home, root, bare):
        directory.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items() if not k.startswith(('GIT_', 'MAGS_'))}
    env.update(HOME=str(home), XDG_CONFIG_HOME=str(home), GIT_ALLOW_PROTOCOL='',
               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull,
               GIT_AUTHOR_NAME='Studio Lab', GIT_AUTHOR_EMAIL='lab@example.invalid',
               GIT_COMMITTER_NAME='Studio Lab', GIT_COMMITTER_EMAIL='lab@example.invalid',
               GIT_AUTHOR_DATE='2026-01-01T00:00:00Z', GIT_COMMITTER_DATE='2026-01-01T00:00:00Z',
               GIT_TERMINAL_PROMPT='0', GIT_OPTIONAL_LOCKS='0', GIT_NO_REPLACE_OBJECTS='1')

    def git(folder, *args, data=b'', expected=0):
        result = subprocess.run(['git', '-c', 'core.hooksPath='+os.devnull, *args],
                                env=env, cwd=folder, capture_output=True, input=data, timeout=15)
        need(result.returncode == expected, 'Unexpected local Git result for '+args[0])
        return result.stdout.decode().strip()

    def commit(folder, title, parent=None):
        blob = git(folder, 'hash-object', '-w', '--stdin', data=title.encode())
        tree = git(folder, 'mktree', data=f'100644 blob {blob}\tBeacon.txt\n'.encode())
        args = ['-p', parent] if parent else []
        return git(folder, 'commit-tree', tree, *args, '-m', title)

    git(root, 'init', '--template=', '-b', 'pier')
    git(bare, 'init', '--template=', '--bare', '-b', 'pier')
    base = commit(root, 'Pier')
    need(base == commit(bare, 'Pier'), 'Fixture commits must share the same exact base')
    source = root if push else bare
    first = commit(source, 'Ferry', base)
    last = commit(source, 'Beacon', first)
    target = commit(bare, "Other beacon", base) if fork else base if push else last
    git(bare, 'update-ref', 'refs/heads/pier', target)
    git(root, 'update-ref', 'refs/heads/pier', last if push else base)
    if pull:
        # Match a prior Fetch without any transport or object copy.
        need(first == commit(root, 'Ferry', base) and last == commit(root, 'Beacon', first),
             'Independently created committed histories disagree')
    git(root, 'update-ref', 'refs/remotes/origin/pier', last if pull else base)
    url = 'file://'+str(bare)
    origin = hashlib.sha256(url.encode()).hexdigest()
    git(root, 'remote', 'add', 'origin', url)
    git(root, 'branch', '--set-upstream-to=origin/pier', 'pier')
    badge = secrets.token_hex(16)
    (root/'.mags-disposable').touch()
    (root/'.git/mags-origin-preview').write_text(badge)
    work = root/'Beacon.txt'
    work.write_text('Staged edit')
    git(root, 'add', '--', work.name)
    work.write_text('Unstaged edits must survive')
    if blocked == "conflict":
        stages = []
        for i, content in enumerate((b"base", b"ours", b"theirs"), 1):
            blob = git(root, "hash-object", "-w", "--stdin", data=content)
            stages.append(f"100644 {blob} {i}\tDifferent.txt")
        (root/"Different.txt").write_text("private resolution draft")
        git(root, "update-index", "--index-info", data=("\n".join(stages)+"\n").encode())
    if blocked == "lock":
        lock = root / ".git/refs/heads/pier.lock"
        with lock.open("xb") as handle:
            handle.write(b"Owned by another operation")

    def check():
        if blocked == "conflict":
            need(git(root, "ls-files", "-u").splitlines() == stages
                 and (root/"Different.txt").read_text() == "private resolution draft",
                 "Conflict stage or unrelated resolution draft changed")
        if blocked == "lock":
            need(lock.read_bytes() == b"Owned by another operation", "Foreign lock changed")
        if pull:
            need(git(root, 'rev-parse', 'HEAD') == base
                 and git(root, 'rev-parse', 'refs/remotes/origin/pier') == last
                 and git(bare, 'rev-parse', 'refs/heads/pier') == last
                 and git(root, 'rev-list', '--left-right', '--count', 'HEAD...origin/pier').split() == ['0', '2']
                 and git(root, 'diff-tree', '-r', '--no-ext-diff', '--no-textconv', '--name-status',
                         'HEAD', 'origin/pier') == 'M\tBeacon.txt'
                 and git(root, 'show', ':Beacon.txt') == 'Staged edit'
                 and work.read_bytes() == b'Unstaged edits must survive',
                 'Pull target, file set or local edits changed')
        elif push:
            need(git(root, 'rev-parse', 'HEAD') == last
                 and git(root, 'rev-parse', 'refs/remotes/origin/pier') == base
                 and git(bare, 'rev-parse', 'refs/heads/pier') == target
                 and (not fork or git(root,'cat-file','--batch-check',data=(target+'\n').encode()) == target+' missing')
                 and git(root, 'rev-list', '--left-right', '--count', 'HEAD...origin/pier').split() == ['2', '0']
                 and git(root, 'diff-tree', '-r', '--no-ext-diff', '--no-textconv', '--name-status',
                         'origin/pier', 'HEAD') == 'M\tBeacon.txt'
                 and git(root, 'show', ':Beacon.txt') == 'Staged edit'
                 and work.read_bytes() == b'Unstaged edits must survive'
                 and git(bare, 'cat-file', '--batch-check', data=(last+'\n').encode()) == last+' missing',
                 'Push changed the destination, committed work, index, or unstaged draft')
        else:
            need(git(root, 'cat-file', '--batch-check', data=(last+'\n').encode()) == last+' missing',
                 'Origin commit was unexpectedly present in local objects')
        return manifest(root/'.git'), manifest(bare), work.read_bytes()

    env.update(MAGS_EDITOR='1', MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM='1',
               MAGS_CHECK_INPUT='workspace', MAGS_ORIGIN_PREVIEW=badge)
    if fork:
        env['MAGS_ORIGIN_FORK'] = '1'
        return (base, first, last, origin, target), env, check
    return (base, first, last, origin), env, check


def run(binary, out, refresh=False, impact=False, pull=False, push=False, stale=False, blocked=None, fork=False, tracking=False):
    need(not blocked or (push and not refresh and not stale), "Use --push --blocked conflict or lock separately")
    need(not stale or (push and not refresh), "Recovery needs --push without --refresh")
    binary = binary.resolve(strict=True)
    out = out.resolve()
    need(not fork or (push and not (refresh or stale or blocked)), "Use --push --fork separately")
    need(not tracking or fork, "Use --tracking with --push --fork")
    ids, env, check = fixture(out, pull, push, blocked, fork)
    if tracking:
        env["MAGS_ORIGIN_TRACKING"]="1"
    before = check()
    project = None
    if pull or push:
        impact = True
        env['MAGS_ORIGIN_PULL' if pull else 'MAGS_ORIGIN_PUSH'] = '1'
        project = hashlib.sha256(str(out/'Workspace').encode()).hexdigest()
    if blocked:
        env["MAGS_ORIGIN_BLOCKED"] = blocked
    if stale:
        env["MAGS_ORIGIN_STALE"] = "1"
    if refresh:
        env['MAGS_ORIGIN_REFRESH'] = '1'
    if impact:
        env['MAGS_ORIGIN_NET'] = '1'
    log = out/'input.log'
    with log.open('xb') as output:
        with subprocess.Popen([binary], env=env, stdout=output, stderr=subprocess.STDOUT) as app:
            (out/'pid').write_text(str(app.pid))
            try:
                app.wait(timeout=55)
            except subprocess.TimeoutExpired:
                app.terminate()
                raise
            need(app.returncode == 0, 'Desktop failed')
    need(check() == before, 'Repository, origin, index, objects or staged/working content changed')
    receipt = verify(log.read_text(), *ids[:4], refresh, impact, project if pull else None, project if push else None, stale, blocked, ids[4] if fork else None, tracking)
    proof = dict(inputs=8, localReads=2, cachedHeadEqual=not (pull or push),
                 checked=receipt, unchanged=True, receivedRemoteObjects=False)
    if pull:
        proof.update(preview="Pull", fastForwardOnly=True, commitsBehind=2, writes=0)
    if blocked:
        proof.pop("localReads")
        proof.update(operation="Push", refused=blocked, writes=0, published=False, explicitLocalRefresh=True,
                     previewAttempts=1)
    elif fork:
        proof.update(preview="Diverged", fastForward=False, commitsAhead=2, originCommits=1, writes=0, published=False)
    elif push:
        proof.update(preview="Push", fastForwardOnly=True, commitsAhead=2, writes=0, published=False)
    if tracking:
        proof.update(inputs=10,trackingCompared=True,sameReceipt=True)
    if stale:
        proof.update(expired=True, explicitLocalRefresh=True)
    if refresh or stale:
        proof.update(inputs=12, localReads=3, checkedAgain=True, retiredReceipt=True)
    (out/'verified.json').write_text(json.dumps(proof, indent=2)+'\n')
    print(json.dumps(proof))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('out', type=Path)
    parser.add_argument('--refresh', action='store_true',
                        help='Click Check again and confirm that an equal local status retires the old origin preview')
    parser.add_argument('--impact', action='store_true',
                        help='Require the painted net path, before/after Git blob identities and local overwrite warning')
    parser.add_argument('--pull', action='store_true',
                        help='Prove live origin equals the tracking ref while the checkout is two commits behind')
    parser.add_argument('--tracking', action='store_true', help='Open Fetch impact and return to the same fork review')
    parser.add_argument('--fork', action='store_true',
                        help='With --push, compare both sides against their shared base without transferring objects')
    parser.add_argument('--push', action='store_true',
                        help='Two local commits ahead of the verified origin with mixed local edits excluded')
    parser.add_argument('--stale', action='store_true',
                        help='Wait for a real Push preview expiry, then refresh locally before a new read')
    parser.add_argument('--blocked', choices=("conflict", "lock"),
                        help='Require an unrelated three-stage conflict or foreign branch lock to block the review')
    args = parser.parse_args()
    run(args.binary, args.out, args.refresh, args.impact, args.pull, args.push, args.stale, args.blocked, args.fork, args.tracking)
