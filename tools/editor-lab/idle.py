"""Measure active / idle / resumed wire 2 captures in a clean, marked lab."""
import argparse
import json
import math
import os
from pathlib import Path
import socket
import struct
import subprocess
import time
import uuid

from probe import call


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def read_phase(client, stream, idle, seconds, previous):
    # Only the low-rate bit is used. Never request Game or create an input device.
    client.sendall(bytes([32 if idle else 0]))
    begin = time.monotonic()
    ages, gaps, drops = [], [], []
    last = begin
    while last - begin < seconds:
        header = stream.read(56)
        require(len(header) == 56, 'stream ended before the next frame')
        seq, stamp, lost, w, h, size, kind = struct.unpack('<7Q', header)
        require((w, h, size, kind) == (1280, 720, 3686400, 0), 'unexpected frame')
        require(seq > previous, 'repeated or reordered sequence')
        require(len(stream.read(size)) == size, 'short frame')
        current = time.monotonic()
        previous = seq
        # The two readbacks already scheduled on a transition may still arrive.
        if current - begin > 1.5:
            ages.append(time.time_ns() // 1000000 - stamp)
            gaps.append(round((current - last) * 1000, 1))
            drops.append(lost)
        last = current
    require(ages, 'no stable observations')
    return previous, dict(fps=round(len(ages)/(last-begin-1.5), 2), samples=len(ages),
                          p95_ms=sorted(ages)[math.ceil(.95*len(ages))-1],
                          worst_gap_ms=max(gaps), drops=drops[-1]-drops[0])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('project', type=Path)
    parser.add_argument('--seconds', type=int, default=10)
    parser.add_argument('--cycles', type=int, default=1)
    parser.add_argument('--observer', type=Path, help='Compiled visibility.swift')
    args = parser.parse_args()
    require(6 <= args.seconds <= 600 and 1 <= args.cycles <= 100, 'invalid bounds')
    p = args.project.resolve(strict=True)
    ping = call(p, 'ping', {})
    epoch = ping['epoch']
    def status():
        return call(p, 'editor_objects', dict(action='status', editorEpoch=epoch))
    state = status()
    require(not state['playing'] and not state['dirty'] and
            state['activeScene'] == 'Assets/North Pier.unity', 'requires clean, idle North Pier')
    token = uuid.uuid4().hex
    address = Path('/tmp/mags-' + token)
    address.mkdir(mode=0o700)
    session = dict(owner=token, editorEpoch=epoch)
    opened = False
    client = None
    errors = []
    try:
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(address/'frames'))
            listener.listen(1)
            listener.settimeout(6)
            handshake = call(p, 'viewport_open', session)
            opened = True
            require(handshake['wire'] == 2 and handshake.get('idleThrottle') is True,
                    'peer does not support idle cadence')
            client, _ = listener.accept()
            client.settimeout(5)
            with client.makefile('rb') as stream:
                require(stream.read(32) == token.encode('ascii'), 'owner mismatch')
                seq = 0
                for i in range(args.cycles):
                    result = {}
                    for phase in ('active', 'idle', 'resumed'):
                        seq, result[phase] = read_phase(client, stream, phase == 'idle', args.seconds, seq)
                        if args.observer:
                            vis = json.loads(subprocess.check_output([str(args.observer),str(os.getpid()),
                                                                    str(ping['pid'])], timeout=5))
                            result[phase]['editor'] = vis['editor']
                    rss = int(subprocess.check_output(['ps', '-o', 'rss=', '-p', str(ping['pid'])]))
                    fast = min(result['active']['fps'], result['resumed']['fps'])
                    ok = 0.5 <= result['idle']['fps'] <= 1.5 and fast > 2 * result['idle']['fps']
                    if not ok:
                        errors.append(i+1)
                    print(json.dumps(dict(cycle=i+1, editor_kib=rss, cadence_ok=ok, **result)), flush=True)
                    require(rss < 4*1024*1024, 'Editor exceeded the lab memory limit')
                    after = status()
                    require(all(after[k] == state[k] for k in ('playing', 'dirty', 'activeScene', 'selection')),
                            'fixture state changed')
    finally:
        try:
            if opened:
                require(call(p, 'viewport_close', session)['closed'], 'close was not confirmed')
        finally:
            if client is not None:
                client.close()
            (address/'frames').unlink(missing_ok=True)
            address.rmdir()
    require(call(p, 'ping', {})['epoch'] == epoch, 'Editor epoch changed')
    require(not errors, f'cadence checks failed in cycles {errors}')
    print('Active, idle and resumed rates verified. Editor session and selection preserved.')


if __name__ == '__main__':
    main()
