"""Two-object Workspace replay. Both the missing object and its repair stay in a disposable bare origin."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time
import uuid
from typing import NamedTuple

from review_inputs import need

KEYS = ('ctrl-0 right right right ctrl-alt-l ctrl-shift-alt-l fetch-object down ctrl-alt-l '
        'ctrl-shift-alt-l fetch-object hold-repair ctrl-shift-alt-l up ctrl-alt-l '
        'ctrl-shift-alt-l down ctrl-alt-l ctrl-shift-alt-l fetch-object ctrl-alt-l up ctrl-alt-l finish').split()
PREFIX = 'MAGS_LFS_PARTIAL '


def expected_rows(head, digests):
    rows = []
    for i, key in enumerate(KEYS):
        selected = int(8 <= i <= 13 or 17 <= i <= 21)
        review = i in (6, 10, 19)
        state = ('review' if review else 'saved' if i in (7, 20) else 'failed' if 11 <= i <= 13 else 'idle')
        check = ('Missing' if review or i in (5, 9, 18) else
                 'Matched' if i in (7, 15, 16, 20, 21, 23) else None)
        receipts = []
        if i >= 11:
            success = i >= 20
            receipts.append(dict(index=1, digest=digests[1], head=head, verified=success,
                                 error=None if success else 'Download',
                                 cache='Matched' if success else 'Missing', attempts=1 + int(success)))
        if i >= 7:
            receipts.append(dict(index=0, digest=digests[0], head=head, verified=True,
                                 error=None, cache='Matched', attempts=1))
        rows.append(dict(i=i, key=key, index=selected, view=min(max(0, i-1), 3), status=state,
                         target=digests[selected] if i >= 4 else None, check=check, receipts=receipts))
    return rows


def verify(data, head, digests, before_repair=False):
    need('MAGS_LFS_GUARD' not in data and 'MAGS_RECEIPT' not in data and 'MAGS_POINTER' not in data,
         'Blocked or unrelated action in the LFS lab')
    clicks = re.findall(r'^MAGS_LFS_CONFIRM index=(\d+)$', data, re.M)
    need(clicks == (['0', '1'] if before_repair else ['0', '1', '1']),
         f'Wrong confirmed rows or missed button before the transfer readback ({len(clicks)} clicks)')
    rows = [json.loads(line[len(PREFIX):]) for line in data.splitlines() if line.startswith(PREFIX)]
    wanted = expected_rows(head, digests)
    if before_repair:
        wanted = wanted[:12]
    need(len(rows) == len(wanted), f'Expected {len(wanted)} LFS observations, received {len(rows)}')
    for i, (row, expected) in enumerate(zip(rows, wanted)):
        need(json.dumps(row, sort_keys=True) == json.dumps(expected, sort_keys=True),
             f'Changed identity, cache state, retry count or approval at step {i}')
    checks = ['Missing', 'Missing'] if before_repair else ['Missing', 'Missing', 'Matched', 'Missing', 'Matched', 'Matched']
    need(re.findall(r'^MAGS_LOCAL_LFS (\w+)$', data, re.M) == checks, 'Unexpected local check or missing recheck')
    # Counts alone would accept a click replayed at the wrong point, or a
    # cache result delivered before the new user-initiated check.
    evidence = [line.split(' ', 1)[0] if line.startswith(PREFIX) else line for line in data.splitlines()
                if line.startswith((PREFIX, 'MAGS_LFS_CONFIRM', 'MAGS_LOCAL_LFS'))]
    sequence = []
    for i, row in enumerate(wanted):
        sequence.append('MAGS_LFS_PARTIAL')
        if row['key'] == 'ctrl-alt-l':
            sequence.append('MAGS_LOCAL_LFS ' + wanted[i+1]['check'])
        if row['key'] == 'fetch-object':
            sequence.append(f"MAGS_LFS_CONFIRM index={row['index']}")
    need(evidence == sequence, 'LFS check or approval appeared outside its exact input step')
    return rows


class Identity(NamedTuple):
    device: int
    inode: int
    size: int
    mtime_ns: int
    mode: int
    uid: int
    gid: int
    links: int
    digest: str
    ctime_ns: int


def identity(path, digest):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_size <= 512,
         'Not an isolated small fixture cache entry')
    before = path.stat()
    with path.open('rb') as stream:
        s = os.fstat(stream.fileno())
        actual = hashlib.sha256(stream.read(513)).hexdigest()
    # Do not compare access time. Reading the bytes can update it.
    def snapshot(info):
        return Identity(info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_mode,
                        info.st_uid, info.st_gid, info.st_nlink, actual, info.st_ctime_ns)
    receipt = snapshot(s)
    need(snapshot(before) == receipt == snapshot(path.stat()) and s.st_size <= 512
         and s.st_nlink == 1 and actual == digest,
         'Replaced, multiply linked or incorrect LFS payload')
    return receipt


def after_local_fetch(before, source, cached):
    # The file transport can temporarily link the origin payload into its
    # scratch cache. Creation/removal changes ctime even after all temporary
    # links close. All content, inode, permissions and final link count must
    # still match. Outside this first fetch, include ctime in equality too.
    need(before._replace(ctime_ns=source.ctime_ns) == source,
         'Origin payload changed during its approved download')
    need((source.device, source.inode) != (cached.device, cached.inode)
         and source.digest == cached.digest and source.size == cached.size,
         'Cache object aliases the origin or does not contain its verified payload')


def run_partial(binary, out, env, state, objects, repair_data):
    root = out/'Lab'
    token = uuid.uuid4().hex
    cache = root/'.git'
    remote = out/'origin.git'
    for path in (root, cache, remote):
        need(path.is_dir() and path.resolve(strict=True) == path, 'Non-canonical lab path')
    need(env.get('MAGS_CHECK_INPUT') == 'lfs-fetch' and (root/'.mags-disposable').is_file()
         and (cache/'mags-lfs-fixture').is_file() and not (root/'ProjectSettings').exists(),
         'Not the dedicated LFS transfer fixture')
    digests = [obj.name for obj in objects]
    missing = hashlib.sha256(repair_data).hexdigest()
    relative = Path('lfs/objects', missing[:2], missing[2:4], missing)
    need(len(set(digests)) == 2 and objects[1] == relative, 'Invalid repair identity')
    restored = remote/relative
    first, second = (cache/obj for obj in objects)
    need(not any(os.path.lexists(path) for path in (first, second, restored)), 'Initial cache was not empty')
    with (cache/'mags-lfs-partial').open('x') as marker:
        marker.write(token)
    env.update(MAGS_LFS_PARTIAL=token, GIT_OPTIONAL_LOCKS='0')
    before = state()
    head = before[0].decode().strip()
    origin_one = identity(remote/objects[0], digests[0])
    original = paused_origin = origin_two = None
    log = out/'input.log'
    stop = time.monotonic()+75
    with log.open('xb') as stream, subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT) as app:
        try:
            while app.poll() is None:
                need(time.monotonic() < stop, 'Workspace LFS replay timed out')
                if original is None:
                    data = log.read_text()
                    if any(line.startswith(PREFIX) and '"hold-repair"' in line for line in data.splitlines(keepends=True)
                           if line.endswith('\n')):
                        verify(data, head, digests, before_repair=True)
                        original = identity(first, digests[0])
                        paused_origin = identity(remote/objects[0], digests[0])
                        after_local_fetch(origin_one, paused_origin, original)
                        need(not os.path.lexists(second) and state() == before, 'Partial result touched other files')
                        need(restored.parent.resolve(strict=True) == restored.parent and cache.resolve() == cache,
                             'Repair paths changed')
                        with restored.open('xb') as data_file:
                            data_file.write(repair_data)
                        origin_two = identity(restored, missing)
                        with (cache/'mags-lfs-repaired').open('x') as ack:
                            ack.write(token)
                time.sleep(.03)
        finally:
            if app.poll() is None:
                app.kill()
    data = log.read_text()
    need(app.returncode == 0 and token not in data, 'Desktop failed or leaked fixture token')
    rows = verify(data, head, digests)
    need(state() == before and original == identity(first, digests[0]), 'Replayed object one or changed the checkout')
    need(paused_origin == identity(remote/objects[0], digests[0]),
         'First origin object changed after the partial result')
    need(origin_two is not None, 'Missing repair identity')
    completed_origin = identity(restored, missing)
    after_local_fetch(origin_two, completed_origin, identity(second, digests[1]))
    payloads = sorted(path.relative_to(cache) for path in (cache/'lfs/objects').rglob('*') if path.is_file())
    need(payloads == sorted(objects), 'Unexpected cache additions')
    (out/'verified.json').write_text(json.dumps(dict(source='local Git LFS fixture', steps=len(rows),
         partial=rows[11]['receipts'], completed=rows[-1]['receipts'], firstUnchanged=True, checkoutUnchanged=True,
         firstSourceStableAfterRepair=True, sourceAndCacheDistinct=True,
         originCtimeChangedDuringFetch=[origin_one.ctime_ns != paused_origin.ctime_ns,
                                        origin_two.ctime_ns != completed_origin.ctime_ns]), indent=2))
    print('PASS two independent transfers, missing-object refusal, explicit retry of object two only, unchanged first object and checkout')
