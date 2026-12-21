"""Offline, synthetic checks. No bridge, desktop or project is needed."""
import json
import unittest

from check_playtest_frames import verify_review, check


def sample():
    source = dict(session=2, observed=8200, event=4,
                  packets=[dict(stream=0, seq=159, capture=8160, age=40, held=False),
                           dict(stream=0, seq=158, capture=8152, age=48, held=False)])
    lines = ['MAGS_RECEIPT "enter" ok=true ms=900', 'MAGS_CAMERA stream=0 connected',
             'MAGS_RX scene 158 8152 8165 151 1', 'MAGS_RX game 159 8160 8175 132 1',
             'MAGS_GAME step=down playing=true paused=false capture=true game=Some(159)',
             'MAGS_INPUT before=down ', 'MAGS_EVENT_SOURCE ' + json.dumps(source),
             'MAGS_GAME step=up playing=true paused=false capture=true game=Some(250)', 'MAGS_INPUT before=event-row ', 'MAGS_EVENT_RIGHT 3', 'MAGS_EVENT_RIGHT 4']
    for i, stage in enumerate(('pair','game','both','scene','restored','stopped')):
        solo = (None,0,None,1,None,None)[i]
        boxes = [[600,590,140,90],[745,590,140,90]]
        if solo is not None:
            boxes[solo] = [600,590,285,90]
            boxes[1-solo] = None
        time = 10000 + i*2000
        if i == 5:
            lines.extend(['MAGS_RECEIPT "pause" ok=true ms=35', 'MAGS_INPUT before=finish '])
        meta = dict(stage=stage, source=source, at=time, size=[160,90], enlarged=solo,
                    playing=i<5, capture=False, current=2 if i<5 else 3, events=6 if i<5 else 10,
                    liveGame=412+i*10 if i<5 else None, hashes=['a'*64,'b'*64], boxes=boxes)
        lines += ['MAGS_EVENT_FRAME '+json.dumps(meta), 'MAGS_EVENT_HOLD '+stage]
        if i < 4:
            side = int(i>=2)
            x,y,w,h = boxes[side]
            lines.append('MAGS_EVENT_CLICK '+json.dumps(dict(stage=stage,side=side,x=x+w/2,y=y+h/2,
                                                               down=time+550,up=time+655)))
    return '\n'.join(lines)


class Tests(unittest.TestCase):
    def bad(self, *changes):
        for original, new in changes:
            with self.subTest(original=original, new=new):
                trace = sample().replace(original, new)
                self.assertNotEqual(trace, sample())
                with self.assertRaises(ValueError):
                    verify_review(trace)

    def test_review_requires_full_split_when_run_as_a_gate(self):
        result = verify_review(sample())
        self.assertEqual(result['clicks'],4)
        self.assertTrue(result['retainedAfterStop'])
        with self.assertRaises(ValueError):
            check(sample())

    def test_source_scope_and_ages(self):
        self.bad(('scene 158','game 158'), ('8175 132','8201 132'), ('"age": 40','"age": 39'),
                 ('"held": false','"held": true'), ('Some(159)','Some(163)'),
                 ('stream=0 connected','stream=2 connected'), ('"session": 2','"session": 1'))

    def test_no_duplicate_or_misdirected_click(self):
        self.bad(('MAGS_EVENT_RIGHT 3','MAGS_EVENT_RIGHT 3\nMAGS_EVENT_RIGHT 3'),
                 ('MAGS_EVENT_RIGHT 4','MAGS_EVENT_RIGHT 3'), ('"x": 670.0','"x": 740.0'),
                 ('"up": 10655','"up": 10550'), ('"side": 1','"side": 0'),
                 ('MAGS_EVENT_HOLD pair','MAGS_EVENT_HOLD pair\nMAGS_EVENT_FAILED stopped=false'))

    def test_actual_enlargement_and_stop_required(self):
        self.bad(('285, 90','145, 90'), ('"liveGame": null','"liveGame": 412'),
                 ('"current": 3','"current": 2'), ('"events": 10','"events": 11'),
                 ('"playing": false','"playing": true'), ('"capture": false','"capture": true'),
                 ('"b'+'b'*63+'"','"'+'a'*64+'"'))

    def test_stale_source_or_changed_bytes_after_stop(self):
        start, stop = sample().rsplit('MAGS_EVENT_FRAME ', 1)
        for changed in (stop.replace('a'*64,'c'*64), stop.replace('159','163'),
                        stop.replace('745, 590','755, 590'), stop.replace('160, 90','80, 45')):
            self.assertNotEqual(changed,stop)
            with self.assertRaises(ValueError):
                verify_review(start+'MAGS_EVENT_FRAME '+changed)


if __name__ == '__main__':
    unittest.main()
