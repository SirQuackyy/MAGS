"""Prove that Play timing cannot borrow frames across surfaces or Play boundaries."""
import unittest

from check_split import joint_rates, play_receipts, rolling_targets, ruler_selection


def synthetic():
    rows = []
    for i in range(121):
        t = 10000 + 25*i
        for stream, mark in (('scene', 'FRAME'), ('game', 'GAME_FRAME')):
            rows.extend([f'MAGS_RX {stream} {i} {t-12} {t-4} 5 0',
                         f'MAGS_{mark} {i} 12 {t}',
                         f'MAGS_{mark} {i} 12 {t}'])
        step = {0: 'activate', 10: 'letterbox', 20: 'down', 80: 'up', 100: 'ctrl-shift-p', 120: 'ctrl-shift-p'}.get(i)
        if step:
            rows.append(f'MAGS_GAME step={step}')
    return rows


class SplitTests(unittest.TestCase):
    def test_ruler_rejects_missed_and_double_dispatched_keys(self):
        changes = ["MAGS_RULER click 1", "MAGS_RULER right 2",
                   "MAGS_RULER left 1", "MAGS_RULER right 2"]
        self.assertIsNone(ruler_selection([]))
        self.assertEqual(ruler_selection(changes), [1, 2, 1, 2])
        for bad in (changes[1:], changes + changes[-1:], changes[:-1] + ["MAGS_RULER right 1"]):
            with self.assertRaises(ValueError):
                ruler_selection(bad)

    def test_optional_initial_selection_only(self):
        receipts = [(op, 1) for op in ['enter', 'pause', 'step', 'resume', 'exit']]
        select = [('select', 10)]
        self.assertEqual(play_receipts(receipts), play_receipts(select + receipts))
        for unexpected in (select + select + receipts, receipts + select,
                           receipts[1:], receipts[:3]+receipts[2:]):
            with self.assertRaises(ValueError):
                play_receipts(unexpected)

    def test_independent_surfaces_deduplicated_and_first_pause(self):
        result = joint_rates(synthetic())
        for surface in ('scene', 'game'):
            active = result['unpaused'][surface]
            self.assertEqual(active['duration_ms'], 2500)
            self.assertEqual(active['matched'], 100)
            self.assertEqual(result['focused'][surface]['duration_ms'], 2250)
            self.assertEqual(active['max_gap_ms'], 25)
            self.assertEqual(active['min_rolling_1s'], 40)
            self.assertEqual(active['p95_age_ms'], 12)
            self.assertEqual(result['movement'][surface]['matched'], 60)

    def test_first_silence_is_preserved_even_when_later_paints_are_smooth(self):
        rows = [s for s in synthetic() if not (
            s.startswith('MAGS_RX scene ') and int(s.split()[2]) < 20)]
        result = joint_rates(rows)['unpaused']['scene']
        self.assertEqual(result['max_gap_ms'], 500)
        self.assertEqual(result['first_ms'], 500)
        self.assertEqual(result['worst_inter_frame_ms'], 25)
        self.assertEqual(result['min_rolling_1s'], 20)

    def test_no_credit_without_corresponding_arrival(self):
        with self.assertRaises(ValueError):
            joint_rates(s for s in synthetic() if not s.startswith('MAGS_RX game '))
        with self.assertRaises(ValueError):
            joint_rates(s for s in synthetic() if s != 'MAGS_GAME step=up')
        with self.assertRaises(ValueError):
            joint_rates(s.replace('MAGS_FRAME ', 'MAGS_GAME_FRAME ') for s in synthetic())

    def test_secondary_game_can_meet_its_target_below_scene_target(self):
        rows = [s for s in synthetic() if not (
            s.startswith('MAGS_RX game ') and int(s.split()[2]) % 2)]
        results = joint_rates(rows)
        self.assertEqual(results['movement']['game']['min_rolling_1s'], 20)
        self.assertEqual(rolling_targets(results), dict(fps=dict(scene=30, game=15),
            phases=dict(unpaused=True, focused=True, movement=True)))
        rows = [s for s in rows if not (
            s.startswith('MAGS_RX scene ') and int(s.split()[2]) < 20)]
        self.assertFalse(rolling_targets(joint_rates(rows))['phases']['unpaused'])


if __name__ == '__main__':
    unittest.main()
