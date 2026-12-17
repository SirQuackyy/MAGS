"""Pure verifier tests. No Git, desktop or Unity process is started."""
import contextlib
import copy
import io
import json
from pathlib import Path
import tempfile
import unittest

from lfs_partial import after_local_fetch, expected_rows, identity, verify as verify_partial
from workspace_browser import require_transfer_input, require_transfer_intervals
from workspace_sections import CheckpointPeer, verify_contradictions, verify_manual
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
    trace, proof = [], []
    for n, key in enumerate(keys):
        tab = 'Workspace' if n <= 8 else 'Home'
        view = 'Transfer' if n else 'History'
        i = max(0, (n-1)//2)
        trace.append(f'MAGS_REPOSITORY key={key} tab={tab} view={view} row={i} count=Some(4) live=true')
        if n == 1:
            trace.append('MAGS_TRANSFER_DELTA ' + json.dumps(dict(incoming=4, outgoing=0, deleted=1, modified=1, types=0)))
        if n in (1, 3, 5, 7):
            risk = ['NoReportedChange', 'StagedAndWorking', 'Ignored', 'Untracked'][i]
            proof.append(dict(index=i, sha256=[f'{i:064x}']*3))
            trace.append('MAGS_TRANSFER_SCENE ' + json.dumps(dict(revision=41+i, dirty=i == 0, selection=i == 1,
                                                                 scope=i != 3)))
            trace.append('MAGS_TRANSFER_RISK ' + json.dumps(dict(index=i, file=risk, pair='Working' if not i else None,
                         operation=False, unity=['Dirty', 'Dirty', 'ActiveOnly', 'Unverified'][i])))
            trace.append('MAGS_TRANSFER_READ ' + json.dumps(proof[-1]))
    return '\n'.join(trace), proof


class SyncFixtureTests(unittest.TestCase):
    def test_retained_manual_confirmation_is_scoped_and_never_claims_live_evidence(self):
        observations = []
        keys = 'click repeat no-ack click not-started click conflict click restricted click confirmed show return'.split()
        states = 'idle pending pending unconfirmed pending not-started pending conflict pending restricted pending confirmed confirmed'.split()
        attempts = 0
        for key, state in zip(keys, states):
            evidence = dict(state=state, attempts=attempts, disabled=state == 'pending',
                            receipt=state not in ('idle', 'pending'), connected=False)
            observations.append((11 if key == 'return' else 2, dict(step=key, observed=evidence,
                                 mainFocus=True, online=False, source='simulation')))
            attempts += int(key == 'click')
        verify_manual(observations)
        for n, field, value in [(1, 'disabled', False), (2, 'attempts', 2), (2, 'attempts', True), (3, 'state', 'confirmed'),
                                (8, 'connected', True), (10, 'receipt', True), (12, 'state', 'idle')]:
            sample = copy.deepcopy(observations)
            sample[n][1]['observed'][field] = value
            with self.subTest(step=n), self.assertRaises(ValueError):
                verify_manual(sample)
        with self.assertRaises(ValueError):
            verify_manual(observations[:-1])
        with self.assertRaises(ValueError):
            verify_manual(observations[:-1]+[(7,observations[-1][1])])


class ContradictorySyncTests(unittest.TestCase):
    def setUp(self):
        self.samples = []
        warning = ("Sync unconfirmed. The workspace or checkpoint report changed. "
                   "Verify the destination before syncing again.")
        label = "Manual sync pending · waiting for confirmation"
        for i, step in enumerate("click repeat wrong-route click repeat regression show return".split()):
            n = 0 if not i else 1 if i <= 3 else 2
            pending = step in ("repeat", "wrong-route", "regression")
            state = "idle" if not n else "pending" if pending else "unconfirmed"
            paint = None
            if pending:
                paint = dict(visible=True, color=0xa9b7c9, text=label)
            elif n:
                paint = dict(visible=True, color=0xffc577,
                             text=f"Manual sync · {6 if step == 'return' else 1}s ago · {warning}")
            seen = dict(state=state, attempts=n, disabled=pending, receipt=bool(n and not pending),
                        connected=False, presentation=paint, manualHead=None,
                        watch=dict(open=True, conflict=True, checkpoint="Checkpoint 7", route="Local first · harbor"))
            self.samples.append((11 if i == 7 else 2, dict(mainFocus=True, source="simulation",
                                  online=False, step=step, observed=seen)))

    def test_visible_warning_is_exact_and_independent_of_the_live_watch(self):
        verify_contradictions(self.samples)
        with self.assertRaises(ValueError):
            verify_contradictions(self.samples[:-1])
        with self.assertRaises(ValueError):
            verify_manual(self.samples)
        for i, key, value in [
            (2, "attempts", 2), (2, "disabled", False), (3, "state", "confirmed"),
            (3, "presentation", None), (3, "presentation.visible", False),
            (3, "presentation.color", 0x72e3c2), (3, "presentation.text", "Sync unconfirmed"),
            (5, "attempts", 3), (6, "manualHead", 9), (6, "watch.checkpoint", "Checkpoint 9"),
            (6, "watch.conflict", False), (7, "watch.route", "Cloud project · harbor"),
            (7, "presentation.text", self.samples[6][1]["observed"]["presentation"]["text"].replace("1s", "0s")),
        ]:
            bad = copy.deepcopy(self.samples)
            row = bad[i][1]["observed"]
            for field in key.split(".")[:-1]:
                row = row[field]
            row[key.split(".")[-1]] = value
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                verify_contradictions(bad)

    def test_local_peer_only_answers_once_after_the_pending_repeat(self):
        with tempfile.TemporaryDirectory(dir=".") as folder:
            root = Path(folder)
            (root/".git").mkdir()
            (root/".mags-disposable").touch()
            with self.assertRaises(ValueError):
                CheckpointPeer(root)
            (root/".git/mags-sync-fixture").write_text("a"*32)
            peer = CheckpointPeer(root)
            with self.assertRaises(ValueError):
                peer.reply(*self.samples[1])
            for n, i in [(1, 1), (2, 4)]:
                with self.assertRaises(ValueError):
                    peer.request(str(n), 11, self.samples[:i])
                peer.request(str(n), 2, self.samples[:i])
                with self.assertRaises(ValueError):
                    peer.request(str(n), 2, self.samples[:i])
                peer.reply(*self.samples[i])
                with self.assertRaises(ValueError):
                    peer.reply(*self.samples[i])
                lines = (root/f".git/mags-sync-reply-{n}").read_text().splitlines()
                self.assertEqual(lines[2], "MAGS_SYNCED")
                self.assertEqual(lines[-1], ["MAGS_ROUTE cloud harbor", "MAGS_HEAD 6"][n-1])
            peer.verify()
            self.assertEqual([r["attempt"] for r in peer.requests], [1, 2])
            with self.assertRaises(ValueError):
                peer.request("3", 2, self.samples)
            (root/".git/mags-sync-reply-2").write_text("MAGS_SYNCED\n")
            with self.assertRaises(ValueError):
                peer.verify()


class PartialTransferTests(unittest.TestCase):
    def test_open_descriptor_access_time_may_differ_but_metadata_change_is_rejected(self):
        import hashlib
        from types import SimpleNamespace
        from unittest.mock import patch
        with tempfile.TemporaryDirectory(dir='.') as directory:
            source = Path(directory).resolve()/'first'
            source.write_bytes(b'reviewed')
            digest = hashlib.sha256(source.read_bytes()).hexdigest()
            expected = identity(source, digest)
            info = source.stat()
            fields = {key: getattr(info, key) for key in dir(info) if key.startswith('st_')}
            fields['st_atime'] += 1
            fields['st_atime_ns'] += 1_000_000_000
            with patch('lfs_partial.os.fstat', return_value=SimpleNamespace(**fields)):
                self.assertEqual(identity(source, digest), expected)
            for field in ('st_ctime_ns', 'st_mtime_ns', 'st_ino', 'st_nlink'):
                changed = SimpleNamespace(**{**fields, field: fields[field]+1})
                with self.subTest(field=field), patch('lfs_partial.os.fstat', return_value=changed):
                    with self.assertRaises(ValueError):
                        identity(source, digest)

    def test_only_transient_origin_metadata_may_change_during_the_first_local_fetch(self):
        import hashlib
        import os
        with tempfile.TemporaryDirectory(dir='.') as directory:
            root = Path(directory).resolve()
            source, scratch, cached = (root/k for k in ('source', 'scratch', 'cached'))
            source.write_bytes(b'reviewed')
            digest = hashlib.sha256(source.read_bytes()).hexdigest()
            before = identity(source, digest)
            os.link(source, scratch)
            with self.assertRaises(ValueError):
                identity(source, digest)
            cached.write_bytes(scratch.read_bytes())
            scratch.unlink()
            after, copy_id = identity(source, digest), identity(cached, digest)
            after_local_fetch(before, after, copy_id)
            after_local_fetch(before, after._replace(ctime_ns=before.ctime_ns+1), copy_id)
            with self.assertRaises(ValueError):
                after_local_fetch(before, after, after)
            for field in ['mode', 'size', 'inode', 'device', 'links', 'uid', 'gid', 'mtime_ns']:
                changed = after._replace(**{field: getattr(after, field)+1})
                with self.subTest(field=field), self.assertRaises(ValueError):
                    after_local_fetch(before, changed, copy_id)
            source.write_bytes(b'replaced')
            with self.assertRaises(ValueError):
                identity(source, digest)

    def test_only_second_transfer_can_be_retried_after_fresh_missing_check(self):
        head, digests = 'a'*40, ['1'*64, '2'*64]
        rows = expected_rows(head, digests)
        self.assertEqual(rows[11]['receipts'][0]['error'], 'Download')
        self.assertEqual([r['attempts'] for r in rows[-1]['receipts']], [2, 1])
        self.assertEqual([r['i'] for r in rows if r['key'] == 'fetch-object'], [6, 10, 19])

        def log(sample):
            checks = {4:'Missing', 8:'Missing', 14:'Matched', 17:'Missing', 20:'Matched', 22:'Matched'}
            clicks = {6:0, 10:1, 19:1}
            lines = []
            for i, row in enumerate(sample):
                lines.append('MAGS_LFS_PARTIAL '+json.dumps(row))
                if i in clicks:
                    lines.append(f'MAGS_LFS_CONFIRM index={clicks[i]}')
                if i in checks:
                    lines.append('MAGS_LOCAL_LFS '+checks[i])
            return '\n'.join(lines)

        verify_partial(log(rows[:12]), head, digests, before_repair=True)
        verify_partial(log(rows), head, digests)
        for i, child, key, value in [(7, 0, 'digest', digests[1]), (11, 0, 'verified', True),
                                    (11, 0, 'cache', 'Matched'), (13, None, 'status', 'review'),
                                    (14, None, 'receipts', []), (18, None, 'check', None),
                                    (19, None, 'status', 'idle'), (20, 1, 'attempts', 2),
                                    (21, 0, 'head', 'b'*40), (23, 0, 'attempts', 1)]:
            sample = copy.deepcopy(rows)
            entry = sample[i] if child is None else sample[i]['receipts'][child]
            entry[key] = value
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                verify_partial(log(sample), head, digests)
        with self.assertRaises(ValueError):
            verify_partial(log(rows)+'\nMAGS_LOCAL_LFS Matched', head, digests)
        for event in ['MAGS_LOCAL_LFS Missing', 'MAGS_LFS_CONFIRM index=0']:
            lines = log(rows).splitlines()
            i = lines.index(event)
            lines[i-1], lines[i] = lines[i], lines[i-1]
            with self.assertRaisesRegex(ValueError, 'outside its exact input step'):
                verify_partial('\n'.join(lines), head, digests)
        with self.assertRaisesRegex(ValueError, 'missed button'):
            verify_partial(log(rows).replace('MAGS_LFS_CONFIRM index=1', '', 1), head, digests)


class PreviewVerifierTests(unittest.TestCase):
    def test_transfer_identifies_missing_delivery_before_an_integrity_error(self):
        data, _ = transfer_sample()
        require_transfer_input(data, risk=True)
        truncated = '\n'.join([line for line in data.splitlines() if line.startswith("MAGS_REPOSITORY ")][:3])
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

    def test_transfer_rejects_right_hash_delivered_outside_the_selected_row(self):
        data, proof = transfer_sample()
        lines = data.splitlines()
        i = next(i for i, line in enumerate(lines) if line.startswith('MAGS_TRANSFER_READ '))
        lines.insert(i+3, lines.pop(i))
        with self.assertRaisesRegex(RuntimeError, 'Wrong evidence order'):
            verify_risk('\n'.join(lines), proof, True)
        rows = []
        for i in range(28):
            rows.append('MAGS_REPOSITORY key=example')
            if i in (16, 19, 20, 23):
                rows.append('MAGS_TRANSFER_READ {}')
        require_transfer_intervals('\n'.join(rows))
        rows.append('MAGS_TRANSFER_READ {}')
        with self.assertRaisesRegex(RuntimeError, 'outside the selected row'):
            require_transfer_intervals('\n'.join(rows))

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
