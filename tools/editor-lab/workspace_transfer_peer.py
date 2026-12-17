"""Synthetic read-only status peer. This does not launch or contact a real Unity Editor."""
import json
import os
import subprocess
import time
import uuid

from hierarchy_groups import publish
from workspace_browser import require, require_transfer_input


class TransferPeer:
    def __init__(self, root, env):
        require(all((root/p).is_file() for p in ('.mags-disposable', '.git/mags-transfer-fixture',
                '.git/mags-transfer-risk-fixture')) and not (root/'ProjectSettings').exists()
                and not (root/'Library').exists(), 'Expected a new isolated read-only fixture')
        self.mailbox = root/'Library/AgentBridge'
        for name in ('inbox', 'outbox'):
            (self.mailbox/name).mkdir(parents=True)
        self.epoch = uuid.uuid4().hex
        self.identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion='Workspace status fixture')
        self.seen = set()
        self.calls = []
        self.phases = []
        with (root/'.git/mags-transfer-dirty-fixture').open('x') as f:
            f.write(self.epoch)
        env.update(MAGS_TRANSFER_RISK_PEER=self.epoch, MAGS_CHECK_DRAW='1')
        self.heartbeat()

    def heartbeat(self):
        publish(self.mailbox/'heartbeat.json', dict(**self.identity, protocol=1, utcMs=time.time_ns() // 1000000))

    def reply(self, request, phase):
        ident = request['id']
        require(request['protocol'] == 1 and request.get('role') == 'studio' and ident not in self.seen and 0 <= phase <= 3,
                'Duplicate request, bad protocol or invalid preview count')
        self.seen.add(ident)
        command = request['command']
        args = request['args']
        if not self.calls:
            require(command == 'ping' and args == {} and phase == 0 and request['timeoutMs'] == 4000, 'Expected initial identity check')
            self.calls.append('ping')
            return dict(**self.identity, epoch=self.epoch, commands=['ping', 'editor_objects'])
        action = 'snapshot' if len(self.calls) == 1 else 'status'
        expected = dict(action=action, editorEpoch=self.epoch)
        if action == 'status':
            expected['componentOverview'] = True
        require(command == 'editor_objects' and args == expected and request['timeoutMs'] == 6000,
                'Only a single snapshot and read-only status are permitted')
        if not self.phases or self.phases[-1] != phase:
            require(phase == len(self.phases), 'Scene phases skipped or repeated')
            self.phases.append(phase)
        self.calls.append(action)
        # An active scene can be clean while the selection belongs to another
        # loaded, dirty scene. The final sample omits document coverage.
        active = 'Assets/Pier.unity'
        selected = dict(name='Bell', id='fixture-bell', scene='Assets/Other.unity', parent='',
                        position=[0, 0, 0], rotation=[0, 0, 0], scale=[1, 1, 1], dirty=phase == 1)
        state = dict(epoch=self.epoch, treeRevision=3, revision=41+phase, playing=False, paused=False,
                     activeScene=active, dirty=phase == 0, selection=selected,
                     sceneSet=f'{phase+1:032x}' if phase != 3 else '')
        if action == 'snapshot':
            state.update(rows=[dict(selected, depth=0, prefab=False)], limited=False)
        return state

    def run(self, desktop, destination, log, env):
        self.heartbeat()
        with log.open('xb') as output, subprocess.Popen([desktop], cwd=destination, env=env, stdout=output,
                                                        stderr=subprocess.STDOUT) as app:
            start = last = time.monotonic()
            try:
                while app.poll() is None:
                    now = time.monotonic()
                    require(now - start < 45, 'Transfer peer timed out')
                    if now - last > .25:
                        self.heartbeat()
                        last = now
                    for path in (self.mailbox/'inbox').glob('*.json'):
                        require(path.is_file() and not path.is_symlink() and path.stat().st_size < 16384,
                                'Invalid mailbox payload')
                        request = json.loads(path.read_text())
                        require(path.stem == request['id'], 'Mismatched mailbox request ID')
                        count = sum(line.startswith('MAGS_TRANSFER_RISK ') for line in log.read_text().splitlines())
                        result = self.reply(request, min(count, 3))
                        path.unlink()
                        publish(self.mailbox/'outbox'/path.name,
                                dict(id=request['id'], protocol=1, ok=True, result=result))
                    time.sleep(.01)
            finally:
                if app.poll() is None:
                    app.kill()
        require_transfer_input(log.read_text(), risk=True)
        require(app.returncode == 0 and self.phases == [0, 1, 2, 3] and self.calls[:2] == ['ping', 'snapshot']
                and set(self.calls[2:]) == {'status'} and not any((self.mailbox/'inbox').glob('*.json')),
                'Unexpected request, disconnected peer or missing phase')
        require(self.epoch not in log.read_text(), 'Private fixture token leaked into the trace')
        (destination/'peer.json').write_text(json.dumps(dict(source='synthetic', calls=self.calls, phases=self.phases)))
