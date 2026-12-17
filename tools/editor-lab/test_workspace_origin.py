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

    def check(self, rows, extra=''):
        data = '\n'.join('MAGS_ORIGIN_INPUT '+json.dumps(row) for row in rows)
        return verify(data+'\n'+extra,*self.ids)

    def test_correct_local_branch_and_new_commits_including_true_recheck(self):
        self.assertEqual(self.check(self.rows),self.rows[4]['proof'])

    def test_stale_or_unbound_evidence_never_confirms_preview(self):
        for n,key,value in [(2,'tip',self.ids[2]),(3,'branch','elsewhere'),(4,'origin','a'*64),
                            (3,'cached',self.ids[1]),(4,'local',self.ids[2]),(4,'ahead',True),
                            (3,'recent',[]),(4,'summary','Fetched'),(7,'ahead',2)]:
            sample=copy.deepcopy(self.rows)
            sample[n]['proof'][key]=value
            with self.subTest(step=n,field=key),self.assertRaises(ValueError):
                self.check(sample)

    def test_lost_extra_reordered_or_failed_input_is_not_accepted(self):
        for sample in [self.rows[:-1],self.rows+self.rows[-1:],list(reversed(self.rows))]:
            with self.assertRaises(ValueError):
                self.check(sample)
        with self.assertRaises(ValueError):
            self.check(self.rows,'MAGS_ORIGIN_FAILURE wrong owner')


if __name__ == '__main__':
    unittest.main()
