"""Negative controls for the Scene motion evidence gate."""
import unittest

from check_motion import PHASES, frame_spacing, measure, rolling_floor, rolling_stats, widest_gap


def trace():
    out = ['MAGS_CAMERA stream=0 connected', 'MAGS_PIXELS 0 1 0 100',
           'MAGS_RX scene 1 100 110 1 0', 'MAGS_FRAME 1 20 120']
    seq = 1
    for j, (phase, event) in enumerate(PHASES.items()):
        start = 100000 + j*10000
        out.append('MAGS_SWEEP_READY %s drag=None clean=true active=true' % phase)
        out.append('MAGS_SWEEP_BEGIN %s %d' % (phase, start))
        for at in range(start, start+8000, 25):
            seq += 1
            out.extend([f'{event} {at}', f'MAGS_PIXELS 0 {seq} {at} {seq}',
                        f'MAGS_RX scene {seq} {at+5} {at+10} 2 0',
                        f'MAGS_VIEW 0 {seq} {at} {at+15}',
                        f'MAGS_FRAME {seq} 10 {at+15}'])
            if phase == 'docked':
                out.append(f'MAGS_DOCK lighting {seq} 356 200')
        out.append('MAGS_SWEEP_END %s %d' % (phase, start+8000))
        out.append('MAGS_SWEEP_RESTORED ' + phase)
    out.extend(f'MAGS_RECEIPT "{op}" ok=true ms=10'
               for op in ['begin', 'commit', 'undo', 'begin', 'cancel'])
    out.append('MAGS_SWEEP_COMPLETE')
    return '\n'.join(out)


class MotionChecks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.lines = trace()

    def test_good_and_already_selected(self):
        self.assertTrue(measure(self.lines)['pass'])
        self.assertTrue(measure('MAGS_RECEIPT "select" ok=true ms=1\n' + self.lines)['pass'])

    def test_compact_or_mixed_sizes_are_never_credited_as_full_resolution(self):
        full, small = 'MAGS_RESOLUTION 0 1280 720\n', 'MAGS_RESOLUTION 0 960 540\n'
        self.assertTrue(measure(full + self.lines)['pass'])
        for sizes in [small, full + small, 'MAGS_RESOLUTION 0 1920 1080\n']:
            result = measure(sizes + self.lines)
            self.assertTrue(result['restored'])
            self.assertFalse(result['pass'])
            self.assertIn(result['resolution'], ('960x540', 'invalid'))

    def test_no_repaint_or_idle_credit(self):
        import re
        frozen = re.sub(r'(MAGS_PIXELS 0 \d+ \d+) \d+', r'\1 42', self.lines)
        self.assertEqual(measure(frozen)['phases']['rotate']['changed'], 0)
        missing = self.lines.replace('MAGS_VIEW', 'MISSING')
        self.assertFalse(measure(missing)['pass'])
        repeated = self.lines.replace('MAGS_FRAME', 'MAGS_FRAME 1 10 1\nMAGS_FRAME')
        self.assertEqual(measure(repeated)['phases']['pan']['changed'], 320)

    def test_partial_or_frozen_exact_comparison_overrides_samples(self):
        exact = ''.join(f'MAGS_DELTA 0 {s} 1\n' for s in range(1, 2242))
        self.assertTrue(measure(exact+self.lines)['pass'])
        self.assertFalse(measure(exact.split('\n', 1)[1]+self.lines)['pass'])
        frozen = exact.replace(' 1\n', ' 0\n')
        self.assertEqual(measure(frozen+self.lines)['phases']['orbit']['changed'], 0)

    def test_dock_cannot_borrow_a_single_unrelated_paint(self):
        other = self.lines.replace('MAGS_DOCK lighting', 'MAGS_DOCK review')
        result = measure('MAGS_DOCK lighting 1 356 200\n' + other)
        self.assertFalse(result['pass'])
        self.assertEqual(result['phases']['docked']['changed'], 0)

    def test_lighting_requires_a_docked_paint_for_each_action(self):
        result = measure('MAGS_SWEEP_LIGHTING\n' + self.lines)
        self.assertFalse(result['pass'])
        self.assertEqual(result['phases']['rotate']['changed'], 0)
        self.assertEqual(result['phases']['docked']['changed'], 320)

    def test_immediate_gate_needs_full_frame_evidence(self):
        self.assertFalse(measure('MAGS_SWEEP_IMMEDIATE\n' + self.lines)['pass'])

    def test_spacing_excludes_press_and_release_and_counts_slow_frames(self):
        for stamps in ([], [150]):
            self.assertEqual(frame_spacing(stamps)['inter_frame_samples'], 0)
            self.assertIsNone(frame_spacing(stamps)['p99_inter_frame_ms'])
        result = frame_spacing([80, 113, 147, 197, 248, 248])
        self.assertEqual(result['inter_frame_samples'], 5)
        self.assertEqual(result['p99_inter_frame_ms'], 51)
        self.assertEqual(result['inter_frame_over_budget'], 3)
        self.assertEqual(result['inter_frame_over_50ms'], 1)
        result = measure(self.lines)['phases']['translate']
        self.assertEqual(result['worst_inter_frame_ms'], 25)
        self.assertEqual(result['inter_frame_samples'], 319)

    def test_rolling_pass_can_still_contain_a_hitch(self):
        stamps = [t for t in range(2000) if t % 20 == 0 and not 600 <= t < 740]
        self.assertGreaterEqual(rolling_floor(stamps, 0, 2000), 30)
        self.assertEqual(frame_spacing(stamps)['worst_inter_frame_ms'], 160)
        self.assertEqual(frame_spacing(stamps)['inter_frame_over_budget'], 1)

    def test_stall_across_second_boundary(self):
        times = [t for t in range(0, 2000, 25) if not 800 <= t < 1200]
        self.assertEqual(rolling_floor(times, 0, 2000), 24)

    def test_every_window_against_direct_count(self):
        import random
        rand = random.Random(413)
        for end in (1000, 1001, 1700, 3000):
            for stamps in ([], [0, 0, 999], sorted(rand.randrange(end) for _ in range(end//30))):
                brute = [sum(t <= stamp < t+1000 for stamp in stamps)
                         for t in range(end-999)]
                result = rolling_stats(stamps, 0, end)
                self.assertEqual(result['rolling_windows'], len(brute))
                self.assertEqual(result['min_rolling_1s'], min(brute))
                self.assertEqual(result['slowest_start_ms'], brute.index(min(brute)))
                self.assertEqual(result['below_30_windows'], sum(n < 30 for n in brute))
        with self.assertRaises(ValueError):
            rolling_stats([30, 20], 0, 2000)

    def test_break_down_gap_and_keep_timestamps_optional(self):
        self.assertEqual(widest_gap([50, 120, 155, 160, 300], 100, 200), 40)
        self.assertEqual(widest_gap([], 10, 160), 150)
        result = measure(self.lines, timeline=True)['phases']['pan']
        self.assertEqual(result['times'][0], 15)
        self.assertEqual(result['p95_frame_age_ms'], 10)
        self.assertEqual(result['below_30_windows'], 0)
        self.assertEqual(result['longest_silence_inside_gap_ms']['paint'], 25)
        self.assertNotIn('times', measure(self.lines)['phases']['pan'])

    def test_release_receipts_are_separate_from_paint_latency(self):
        log = self.lines.replace('"commit" ok=true ms=10', '"commit" ok=true ms=380')
        result = measure(log)
        self.assertTrue(result['pass'])
        self.assertEqual(result['edit_receipts'][1], dict(action='commit', ok=True, elapsed_ms=380))
        self.assertEqual(result['phases']['translate']['p95_input_ms'], 15)
        failed = measure(log.replace('"undo" ok=true', '"undo" ok=false'))
        self.assertFalse(failed['pass'])
        self.assertFalse(failed['edit_receipts'][2]['ok'])

    def test_no_credit_for_paints_before_receipt(self):
        import re
        late = re.sub(r'^(MAGS_RX scene \d+ \d+) \d+', r'\1 999999', self.lines,
                      flags=re.MULTILINE)
        result = measure(late)
        self.assertFalse(result['pass'])
        self.assertEqual(result['phases']['rotate']['changed'], 0)

    def test_an_unavailable_camera_invalidates_a_trace(self):
        self.assertFalse(measure(self.lines+'\nMAGS_CAMERA stream=0 unavailable reason=order')['pass'])

    def test_no_credit_for_wrong_inputs_or_double_undo(self):
        for old, new in [('MAGS_MOTION Pan', 'MAGS_MOTION Orbit'),
                         ('MAGS_DOCK lighting', 'MAGS_DOCK review'),
                         ('MAGS_SWEEP_COMPLETE', 'MAGS_RECEIPT "undo" ok=true ms=1\nMAGS_SWEEP_COMPLETE')]:
            self.assertFalse(measure(self.lines.replace(old, new))['pass'])


if __name__ == '__main__':
    unittest.main()
