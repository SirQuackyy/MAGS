"""Pure evidence verifier tests. No Git or desktop processes."""
import copy
import json
import unittest
from workspace_origin import verify


class OriginPreviewTests(unittest.TestCase):
    def setUp(self):
        self.ids = base, first, last, url = ('1'*40, '2'*40, '3'*40, '4'*64)
        blank = dict(branch='pier',local=base,cached=base,origin=url,tip=None,
                     ahead=None,recent=None,summary=None)
        receipt = dict(blank,tip=last,ahead=2,recent=[[last,'Beacon'],[first,'Ferry']],
                       summary='2 new commits at origin')
        self.rows = [dict(step=k, proof=copy.deepcopy(v)) for k,v in [
            ('ctrl-0',None),('left',None),('preview',blank),('recheck',receipt),
            ('receipt',receipt),('right',None),('left',None),('return',blank)]]

    def check(self, rows, extra='', refresh=False, impact=False, pull=None, push=None, stale=False, blocked=None):
        data = '\n'.join('MAGS_ORIGIN_INPUT '+json.dumps(row) for row in rows)
        return verify(data+'\n'+extra,*self.ids,refresh=refresh,impact=impact,pull_project=pull,push_project=push,stale=stale,blocked=blocked)

    def test_correct_local_branch_and_new_commits_including_true_recheck(self):
        self.assertEqual(self.check(self.rows),self.rows[4]['proof'])

    def test_refresh_requires_retired_proof_and_an_explicit_new_read(self):
        rows = copy.deepcopy(self.rows)
        blank = rows[2]['proof']
        receipt = rows[4]['proof']
        rows[5:5] = [dict(step=key, proof=copy.deepcopy(proof)) for key, proof in [
            ('refresh', receipt), ('refreshed', blank), ('preview', blank), ('updated', receipt)]]
        self.assertEqual(self.check(rows, refresh=True), receipt)
        with self.assertRaises(ValueError):
            self.check(self.rows, refresh=True)
        with self.assertRaises(ValueError):
            self.check(rows)
        for n, wrong in [(5, blank), (6, receipt), (7, receipt), (8, blank)]:
            sample = copy.deepcopy(rows)
            sample[n]['proof'] = wrong
            with self.subTest(changed=n), self.assertRaises(ValueError):
                self.check(sample, refresh=True)
        with self.assertRaises(ValueError):
            self.check(rows[:7]+rows[8:], refresh=True)

    def test_stale_or_unbound_evidence_never_confirms_preview(self):
        for n,key,value in [(2,'tip',self.ids[2]),(3,'branch','elsewhere'),(4,'origin','a'*64),
                            (3,'cached',self.ids[1]),(4,'local',self.ids[2]),(4,'ahead',True),
                            (3,'recent',[]),(4,'summary','Fetched'),(7,'ahead',2)]:
            sample=copy.deepcopy(self.rows)
            sample[n]['proof'][key]=value
            with self.subTest(step=n,field=key),self.assertRaises(ValueError):
                self.check(sample)

    def test_net_path_requires_exact_blob_identity_visible_risk_and_no_cached_transfer(self):
        impact = dict(title="Modified    Beacon.txt", count=1, cachedTransfer=False,
                      before=[0o100644, "bf8ae45e4d1e200e1efbfb7edc77f9767c63b52b"],
                      after=[0o100644, "235602b0c1cde532aac407e17bbcdc0248cd68d6"],
                      evidence="File — staged and working edits at risk", warn=True)
        rows = copy.deepcopy(self.rows)
        for row in rows:
            saved = row["proof"]
            if saved is not None:
                saved["net"] = copy.deepcopy(impact) if saved["tip"] else None
        self.assertEqual(self.check(rows, impact=True)["net"], impact)
        with self.assertRaises(ValueError):
            self.check(self.rows, impact=True)
        with self.assertRaises(ValueError):
            self.check(rows)
        for n,key,value in [(3, "count", 2), (4, "title", "Modified    Other.txt"),
                            (3, "before", impact["after"]), (4, "after", [0o100755, impact["after"][1]]),
                            (3, "warn", False), (4, "evidence", "File — no local change reported"),
                            (4, "cachedTransfer", True)]:
            altered = copy.deepcopy(rows)
            altered[n]["proof"]["net"][key] = value
            with self.subTest(step=n, key=key), self.assertRaises(ValueError):
                self.check(altered, impact=True)
        rows[5:5] = [dict(step=k, proof=copy.deepcopy(rows[i]["proof"])) for k,i in
                     [("refresh", 4), ("refreshed", 2), ("preview", 2), ("updated", 4)]]
        self.assertEqual(self.check(rows, refresh=True, impact=True)["net"], impact)
        for i in (6, 7, 11):
            altered = copy.deepcopy(rows)
            altered[i]["proof"]["net"] = impact
            with self.subTest(stale=i), self.assertRaises(ValueError):
                self.check(altered, refresh=True, impact=True)

    def test_pull_keeps_ahead_of_cache_separate_from_behind_origin_and_preserves_both_edits(self):
        project = "6" * 64
        base, _, last, _ = self.ids
        pull = dict(project=project, branch="pier", local=base, origin=last,
                    commits=2, deleted=0, risks=1, cachedDelta=False)
        impact = dict(title="Modified    Beacon.txt", count=1, cachedTransfer=True, pull=pull,
                      before=[0o100644, "bf8ae45e4d1e200e1efbfb7edc77f9767c63b52b"],
                      after=[0o100644, "235602b0c1cde532aac407e17bbcdc0248cd68d6"],
                      evidence="File — staged and working edits at risk", warn=True)
        rows = copy.deepcopy(self.rows)
        for row in rows:
            saved = row["proof"]
            if saved is None:
                continue
            saved.update(cached=last, net=None)
            if saved["tip"]:
                saved.update(ahead=0, recent=[], summary="Origin matched the cached ref",
                             net=copy.deepcopy(impact))
        self.assertEqual(self.check(rows, impact=True, pull=project)["net"], impact)
        with self.assertRaises(ValueError):
            self.check(rows, impact=True)
        with self.assertRaises(ValueError):
            self.check(rows, impact=False, pull=project)
        rows[5:5] = [dict(step=k, proof=copy.deepcopy(rows[i]["proof"])) for k, i in
                     [("refresh", 4), ("refreshed", 2), ("preview", 2), ("updated", 4)]]
        self.assertEqual(self.check(rows, refresh=True, impact=True, pull=project)["net"], impact)
        for index, key, bad in [(3, "project", "f"*64), (4, "branch", "other"),
                                (5, "commits", 0), (8, "origin", base), (8, "local", last),
                                (4, "risks", True), (3, "deleted", 1), (8, "cachedDelta", True)]:
            altered = copy.deepcopy(rows)
            altered[index]["proof"]["net"]["pull"][key] = bad
            with self.subTest(step=index, key=key), self.assertRaises(ValueError):
                self.check(altered, refresh=True, impact=True, pull=project)
        for index in (2, 6, 7, 11):
            altered = copy.deepcopy(rows)
            altered[index]["proof"]["net"] = copy.deepcopy(impact)
            with self.subTest(stale=index), self.assertRaises(ValueError):
                self.check(altered, refresh=True, impact=True, pull=project)

    def test_push_requires_exact_committed_pair_and_local_only_recovery_before_recheck(self):
        project = "6" * 64
        base, _, last, _ = self.ids
        push = dict(project=project, branch="pier", local=last, origin=base,
                    commits=2, deleted=0, risks=1, cachedDelta=False)
        impact = dict(title="Modified    Beacon.txt", count=1, cachedTransfer=True, push=push,
                      before=[0o100644, "bf8ae45e4d1e200e1efbfb7edc77f9767c63b52b"],
                      after=[0o100644, "235602b0c1cde532aac407e17bbcdc0248cd68d6"],
                      evidence="File — staged and working edits excluded", warn=True)
        rows = copy.deepcopy(self.rows)
        for row in rows:
            saved = row["proof"]
            if saved is None:
                continue
            saved.update(local=last, net=None)
            if saved["tip"]:
                saved.update(tip=base, ahead=0, recent=[], summary="Origin matched the cached ref",
                             net=copy.deepcopy(impact))
        self.assertEqual(self.check(rows, impact=True, push=project)["net"], impact)
        with self.assertRaises(ValueError):
            self.check(rows, impact=True, pull=project)
        with self.assertRaises(ValueError):
            self.check(rows, impact=True, push=project, stale=True)
        rows[5:5] = [dict(step=k, proof=copy.deepcopy(rows[i]["proof"])) for k, i in
                     [("recover", 2), ("refreshed", 2), ("preview", 2), ("updated", 4)]]
        rows[5]["proof"]["recover"] = True
        self.assertEqual(self.check(rows, impact=True, push=project, stale=True)["net"], impact)
        for i, key, value in [(3, "local", base), (4, "origin", last), (8, "risks", 0),
                              (8, "project", "f"*64), (8, "commits", True), (3, "branch", "other")]:
            altered = copy.deepcopy(rows)
            altered[i]["proof"]["net"]["push"][key] = value
            with self.subTest(step=i, key=key), self.assertRaises(ValueError):
                self.check(altered, impact=True, push=project, stale=True)
        for i, key, value in [(5, "recover", False), (5, "net", impact), (6, "tip", base),
                              (7, "recover", True), (8, "summary", "Pushed")]:
            altered = copy.deepcopy(rows)
            altered[i]["proof"][key] = value
            with self.subTest(step=i, key=key), self.assertRaises(ValueError):
                self.check(altered, impact=True, push=project, stale=True)
        for key, value in [("before", impact["after"]), ("evidence", "File — staged and working edits at risk")]:
            altered = copy.deepcopy(rows)
            altered[8]["proof"]["net"][key] = value
            with self.assertRaises(ValueError):
                self.check(altered, impact=True, push=project, stale=True)

    def test_blocked_proofs_require_a_painted_reason_no_success_and_a_local_refresh(self):
        for cause, issue, message in [
            ("lock", "Busy", "Git is busy or recovery is pending. Inspect the operation before checking again."),
            ("conflict", "Conflicts", "Git has unresolved files. Review Conflicts, then refresh the local branch."),
        ]:
            project = "6" * 64
            blank = dict(self.rows[2]["proof"], local=self.ids[2], net=None)
            error = dict(issue=issue, message=message, project=project)
            refusal = dict(blank, recover=True, net=error)
            rows = [dict(step=k, proof=copy.deepcopy(v)) for k, v in [
                ("ctrl-0", None), ("left", None), ("preview", blank), ("blocked", refusal),
                ("refreshed", blank), ("right", None), ("left", None), ("return", blank)]]
            self.assertEqual(self.check(rows, impact=True, push=project, blocked=cause), refusal)
            for index, key, wrong in [
                (2, "recover", True), (3, "tip", self.ids[0]), (3, "net", None),
                (3, "net", dict(error, message="Completed")), (3, "net", dict(error, issue="Changed")),
                (4, "net", error), (7, "net", error),
            ]:
                altered = copy.deepcopy(rows)
                altered[index]["proof"][key] = wrong
                with self.subTest(cause=cause, index=index, key=key), self.assertRaises(ValueError):
                    self.check(altered, impact=True, push=project, blocked=cause)
            with self.assertRaises(ValueError):
                self.check(rows, impact=True, push=project)

    def test_lost_extra_reordered_or_failed_input_is_not_accepted(self):
        for sample in [self.rows[:-1],self.rows+self.rows[-1:],list(reversed(self.rows))]:
            with self.assertRaises(ValueError):
                self.check(sample)
        with self.assertRaises(ValueError):
            self.check(self.rows,'MAGS_ORIGIN_FAILURE wrong owner')


if __name__ == '__main__':
    unittest.main()

class DivergenceVerificationTests(unittest.TestCase):
    def test_only_verified_three_way_evidence_survives_two_reads(self):
        import hashlib
        base, first, last, origin, remote = '1'*40, '2'*40, '3'*40, '4'*64, '5'*40
        def entry(value):
            return [0o100644, hashlib.sha1(b'blob %d\0%s' % (len(value), value)).hexdigest()]
        blank = dict(branch='pier', local=last, cached=base, origin=origin, tip=None,
                     ahead=None, recent=None, summary=None, net=None)
        seen = dict(blank, tip=remote, ahead=1, recent=[[remote, "Other beacon"]],
                    summary="1 new commit at origin",
                    net=dict(title="Different edits   ·   Beacon.txt", count=1, base=base,
                             before=entry(b'Pier'), local=entry(b'Beacon'), origin=entry(b'Other beacon'),
                             localCommits=2, originCommits=1, evidence="Local modified   ·   Origin modified",
                             warn=True, uncommitted=True))
        steps = [('ctrl-0',None),('left',None),('preview',blank),('recheck',seen),('receipt',seen),
                 ('right',None),('left',None),('return',blank)]
        def check(items, tracking=False):
            data = '\n'.join('MAGS_ORIGIN_INPUT '+json.dumps(dict(step=k,proof=v)) for k,v in items)
            return verify(data,base,first,last,origin,impact=True,push_project='6'*64,fork=remote,tracking=tracking)
        self.assertEqual(check(steps), seen)
        tracking = dict(seen, net={"title": "Modified    Beacon.txt", "from": base, "to": remote,
            "before": entry(b"Pier"), "after": entry(b"Other beacon"), "commits": 1, "count": 1,
            "summary": "Tracking history   ·   +1   ·   1 changed   ·   0 removed"})
        switched = steps[:5] + [("tracking", tracking), ("back", seen)] + steps[5:]
        self.assertEqual(check(switched, tracking=True), seen)
        with self.assertRaises(ValueError):
            check(steps, tracking=True)
        for key, value in (("from", last), ("before", entry(b"Beacon")), ("to", base), ("count", 0)):
            altered = copy.deepcopy(switched)
            altered[5][1]["net"][key] = value
            with self.subTest(tracking=key), self.assertRaises(ValueError):
                check(altered, tracking=True)
        for key in ('before','local','origin','base','warn','uncommitted','originCommits'):
            altered = copy.deepcopy(steps)
            altered[3][1]['net'][key] = None
            with self.subTest(key=key), self.assertRaises(ValueError):
                check(altered)
