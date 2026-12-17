"""Pure verifier tests. No Git, desktop or Unity process is started."""
import contextlib
import copy
import io
import json
from pathlib import Path
import tempfile
import unittest

from workspace_browser import require_transfer_input
from workspace_conflicts import ARCHIVE_ACTIONS, verify_saved_previews
from workspace_transfer_peer import TransferPeer
from workspace_transfer_risk import verify_risk


class TransferPeerTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(dir='.')
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        (self.root/'.git').mkdir()
        for name in ['.mags-disposable', '.git/mags-transfer-fixture', '.git/mags-transfer-risk-fixture']:
            (self.root/name).touch()
        self.peer = TransferPeer(self.root, {})
        ping = dict(id='ping', protocol=1, command='ping', args={}, role='studio', timeoutMs=4000)
        session = self.peer.reply(ping, 0)
        self.assertEqual(session['epoch'], self.peer.epoch)
        self.assertEqual(session['commands'], ['ping', 'editor_objects'])
        self.peer.reply(self.request('first', 'snapshot'), 0)

    def request(self, ident, action='status'):
        args = dict(editorEpoch=self.peer.epoch, action=action)
        if action == 'status':
            args['componentOverview'] = True
        return dict(id=ident, protocol=1, timeoutMs=6000, command='editor_objects', args=args, role='studio')

    def test_read_only_status_and_revisions(self):
        states = [self.peer.reply(self.request(str(i)), i) for i in range(4)]
        self.assertEqual([s['revision'] for s in states], [41, 42, 43, 44])
        self.assertEqual([s['dirty'] for s in states], [True, False, False, False])
        self.assertEqual([s['selection']['dirty'] for s in states], [False, True, False, False])
        self.assertNotEqual(states[1]['selection']['scene'], states[1]['activeScene'])
        self.assertEqual([bool(s['sceneSet']) for s in states], [True, True, True, False])
        self.assertFalse((self.root/'Assets').exists())

    def test_duplicate_unsupported_and_mutating_requests_refused(self):
        requests = [self.request('first'), self.request('edit', 'save'), self.request('undo', 'undo'),
                    self.request('pick', 'select'), self.request('other', 'snapshot'),
                    dict(self.request('role'), role='other'), dict(self.request('ping-again'), command='ping'),
                    dict(self.request('timeout'), timeoutMs=6001), dict(self.request('proto'), protocol=2)]
        stale = self.request('identity')
        stale['args']['editorEpoch'] = 'other'
        for packet in [*requests, stale]:
            with self.subTest(request=packet['id']), self.assertRaises(RuntimeError):
                self.peer.reply(packet, 0)
        with self.assertRaises(RuntimeError):
            self.peer.reply(self.request('skipped'), 2)


def transfer_sample():
    keys = 'ctrl-0 left ctrl-alt-i down ctrl-alt-i down ctrl-alt-i down ctrl-alt-i ctrl-1 ctrl-alt-i'.split()
    trace = []
    for i, key in enumerate(keys):
        tab = 'Workspace' if i <= 8 else 'Home'
        view = 'Transfer' if i else 'History'
        trace.append(f'MAGS_REPOSITORY key={key} tab={tab} view={view} row={max(0, (i-1)//2)} count=Some(4) live=true')
    trace.append('MAGS_TRANSFER_DELTA ' + json.dumps(dict(incoming=4, outgoing=0, deleted=1, modified=1, types=0)))
    proof = []
    for i, risk in enumerate(['NoReportedChange', 'StagedAndWorking', 'Ignored', 'Untracked']):
        proof.append(dict(index=i, sha256=[f'{i:064x}']*3))
        trace.append('MAGS_TRANSFER_READ ' + json.dumps(proof[-1]))
        trace.append('MAGS_TRANSFER_SCENE ' + json.dumps(dict(revision=41+i, dirty=i == 0, selection=i == 1,
                                                             scope=i != 3)))
        trace.append('MAGS_TRANSFER_RISK ' + json.dumps(dict(index=i, file=risk, pair='Working' if not i else None,
                     operation=False, unity=['Dirty', 'Dirty', 'ActiveOnly', 'Unverified'][i])))
    return '\n'.join(trace), proof


class PreviewVerifierTests(unittest.TestCase):
    def test_transfer_identifies_missing_delivery_before_an_integrity_error(self):
        data, _ = transfer_sample()
        require_transfer_input(data, risk=True)
        truncated = '\n'.join(data.splitlines()[:3])
        with self.assertRaisesRegex(RuntimeError, 'step 3 .*down.*3 of 11'):
            require_transfer_input(truncated, risk=True)
        guard = 'MAGS_TRANSFER_GUARD step=3 key=down reason=inactive window activations=2'
        with self.assertRaisesRegex(RuntimeError, 'inactive window'):
            require_transfer_input(data+'\n'+guard, risk=True)
        with self.assertRaisesRegex(RuntimeError, 'Extra Workspace'):
            require_transfer_input(data+'\n'+data.splitlines()[0], risk=True)

    def test_transfer_declines_misreported_coverage_and_dirty_state(self):
        data, proof = transfer_sample()
        with contextlib.redirect_stdout(io.StringIO()):
            verify_risk(data, proof, True)
        for before, after in [('Dirty', 'ActiveOnly'), ('selection": true', 'selection": false'),
                              ('revision": 44', 'revision": 41'), ('scope": false', 'scope": true'),
                              ('live=true', 'live=false'), ('Ignored', 'NoReportedChange'),
                              ('deleted": 1', 'deleted": 0'), ('StagedAndWorking', 'Staged'),
                              ('"pair": "Working"', '"pair": null'), ('MAGS_TRANSFER_READ', 'SKIPPED')]:
            with self.subTest(value=before), self.assertRaises(RuntimeError):
                verify_risk(data.replace(before, after, 1), proof, True)
        with self.assertRaises(RuntimeError):
            verify_risk(data, proof, False)

    def test_archive_keeps_each_verified_original_and_withholds_a_changed_result(self):
        proofs = [[role, f'{i:040x}', f'{i:064x}'] for i, role in enumerate(['base', 'ours', 'theirs', 'merged'])]
        staged = ['a'*40, 'b'*64, 'c'*64]
        rows = [dict(archive=None, savedPreview=None) for _ in range(11)]
        rows += [dict(step=k, archive=None, savedPreview=None, staged=staged, conflicts=4,
                      receipt=False) for k in ARCHIVE_ACTIONS]
        for i, pos in enumerate([0, 1, 2, 3, 3, 3, 2, 1, 0, 1, 2, 3], 12):
            rows[i].update(archive=[4, pos, 0, int(i >= 17)],
                           savedPreview=None if pos == 3 and i >= 17 else proofs[pos])
        verify_saved_previews(rows, proofs, staged)
        for i, key, value in [(12, 'savedPreview', None), (15, 'savedPreview', proofs[0]),
                              (17, 'savedPreview', proofs[3]), (20, 'savedPreview', None),
                              (23, 'archive', [4, 3, 0, 0]), (24, 'staged', None), (24, 'archive', [4, 3, 0, 1])]:
            altered = copy.deepcopy(rows)
            altered[i][key] = value
            with self.subTest(step=i), self.assertRaises(RuntimeError):
                verify_saved_previews(altered, proofs, staged)


if __name__ == '__main__':
    unittest.main()
