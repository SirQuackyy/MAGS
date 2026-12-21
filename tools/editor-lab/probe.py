"""Protocol 1 diagnostic for an explicitly marked disposable lab. No batch fallback."""
import argparse, json, pathlib, time, uuid

def call(root, command, args, timeout=40, *, lose_reply=False):
    root = root.resolve(strict=True)
    if not (root / '.mags-disposable').is_file():
        raise RuntimeError('needs a marked lab')
    mb = root / 'Library/AgentBridge'
    heartbeat = json.loads((mb / 'heartbeat.json').read_text())
    now = lambda: time.time_ns() // 1_000_000
    if not (heartbeat['protocol'] == 1 and -1000 <= now() - heartbeat['utcMs'] < 5000
            and pathlib.Path(heartbeat['projectPath']).resolve(strict=True) == root
            and not any(heartbeat.get(k) for k in ('isUpdating', 'isCompiling', 'busyJobId'))):
        raise RuntimeError('unavailable, stale, busy or wrong Editor')
    uid = str(uuid.uuid4())
    req = dict(protocol=1, id=uid, command=command, args=args, createdUtcMs=now(),
               role='studio', timeoutMs=timeout * 1000)
    path = mb / 'inbox' / (uid + '.json')
    out = mb / 'outbox' / path.name
    tmp = path.with_suffix('.tmp')
    tmp.write_text(json.dumps(req))
    trace = dict(command=command, id=uid, pid=heartbeat['pid'], dispatch=now())
    tmp.rename(path)
    deadline = time.monotonic() + timeout
    while not out.exists():
        if not path.exists(): trace.setdefault('observedUptake',now())
        if (mb/'jobs'/path.name).exists(): trace.setdefault('observedJob',now())
        if time.monotonic() > deadline:
            path.unlink(missing_ok=True)
            print(json.dumps(trace),flush=True)
            raise TimeoutError('unknown outcome, reconcile before another action')
        time.sleep(.004)
    trace['outbox'] = out.stat().st_mtime_ns // 1_000_000
    if lose_reply:
        # Remove only the response bearing this probe's random correlation ID.
        # Simulate a consumer crash before parsing the acknowledgement.
        out.unlink()
        print(json.dumps(dict(trace, dropped=True)),flush=True)
        raise TimeoutError('lost reply, outcome unknown')
    reply = json.loads(out.read_text())
    assert reply['id'] == uid and reply['protocol'] == 1
    trace.update(received=now(), ok=reply['ok'], duration=reply.get('durationMs'))
    print(json.dumps(trace),flush=True)
    out.unlink()
    if not reply['ok']: raise RuntimeError(reply.get('error'))
    return reply['result']

if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('project',type=pathlib.Path)
    root = parser.parse_args().project
    for name,args in [('ping',{}),('console',{'limit':200}),('scene_graph',{}),
                      ('screenshot',{'view':'camera'}),('play_mode',{'action':'status'}),
                      ('run_tests',{'mode':'EditMode','assemblies':['Pier.Tests']})]:
        result = call(root,name,args)
        (root.parent/(name+'.json')).write_text(json.dumps(result,indent=2))
