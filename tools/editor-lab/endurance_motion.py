"""Repeat direct handle and Inspector sweeps in the same marked interactive Editor."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from check_motion import measure
from probe import call


def require(check, reason):
    if not check:
        raise RuntimeError(reason)


def main(project, desktop, evidence, duration):
    project = project.resolve(strict=True)
    desktop = desktop.resolve(strict=True)
    require((project/'.mags-disposable').is_file(), 'needs a marked lab')
    require(8400 <= duration <= 120000, 'outside GPUI sweep bounds')
    evidence.mkdir(mode=0o700)
    initial = call(project, 'ping', {})
    epoch = initial['epoch']

    def status():
        current = call(project, 'ping', {})
        require((epoch, initial['pid']) == (current['epoch'], current['pid']), 'Editor changed')
        state = call(project, 'editor_objects', dict(action='snapshot', editorEpoch=epoch))
        require(state['playing'] is False and state['dirty'] is False
                and state['activeScene'] == 'Assets/North Pier.unity'
                and len(state['rows']) == 47 and state['rows'][3]['name'] == 'Pier Lantern',
                'expected clean North Pier fixture with both scenes')
        return state

    def rss(pid):
        data = subprocess.run(['ps', '-o', 'rss=', '-p', str(pid)],
                              text=True, capture_output=True)
        return int(data.stdout.strip() or '0')

    results = {}
    start = time.monotonic()
    before = status()
    for mode in ('handles', 'inspector'):
        run = evidence/mode
        run.mkdir(mode=0o700)
        env = dict(os.environ, HOME=str(run), XDG_CONFIG_HOME=str(run/'preferences'),
                   MAGS_CHECK_INPUT='sweep', MAGS_EDITOR='1', MAGS_EDITOR_LAB=str(project),
                   MAGS_TRACE_STREAM='1', MAGS_SWEEP_IMMEDIATE='1', MAGS_SWEEP_MS=str(duration))
        for key in ('MAGS_SWEEP_HANDLES', 'MAGS_SWEEP_LIGHTING', 'MAGS_EDITOR_START', 'MAGS_DISABLE_STREAM',
                    'MAGS_CHECK_MODULES', 'MAGS_CHECK_DRAW'):
            env.pop(key, None)
        if mode == 'handles':
            env['MAGS_SWEEP_HANDLES'] = '1'
        log = run/'input.log'
        memory = []
        with log.open('x') as trace, (run/'memory.jsonl').open('x') as samples:
            with subprocess.Popen([desktop], env=env, stdout=trace, stderr=subprocess.STDOUT) as p:
                deadline = time.monotonic() + 8*duration/1000 + 110
                while p.poll() is None:
                    row = dict(elapsed_s=round(time.monotonic()-start, 1),
                               desktop_kib=rss(p.pid), unity_kib=rss(initial['pid']))
                    memory.append(row)
                    print(json.dumps(row), file=samples, flush=True)
                    if time.monotonic() > deadline or row['desktop_kib'] > 768*1024:
                        p.terminate()
                        try:
                            p.wait(timeout=6)
                        except subprocess.TimeoutExpired:
                            p.kill()
                        raise RuntimeError('desktop exceeded time or memory bound, inspect before another edit')
                    try:
                        p.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        pass
                require(p.returncode == 0, 'preview failed')
        report = measure(log.read_text())
        report['peak_kib'] = {k: max(sample[k] for sample in memory)
                              for k in ('desktop_kib', 'unity_kib')}
        report['active_seconds'] = round(sum(v['seconds'] for v in report['phases'].values()), 3)
        (run/'report.json').write_text(json.dumps(report, indent=2))
        require(report['restored'] and report['exact_pixels'] and report['from_press']
                and report['handles'] == (mode == 'handles'), 'gesture or fixture recovery failed')
        after = status()
        require(after['rows'] == before['rows'] and after['selection']['id'] == before['rows'][3]['id'],
                'fixture changed after a sweep')
        results[mode] = report
        print(mode, report['pass'], report['active_seconds'], flush=True)
        time.sleep(2)
    summary = dict(active_seconds=round(sum(r['active_seconds'] for r in results.values()), 3),
                   passed=all(r['pass'] for r in results.values()), sweeps=results)
    (evidence/'summary.json').write_text(json.dumps(summary, indent=2))
    return summary['passed']


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('project', type=Path)
    parser.add_argument('desktop', type=Path)
    parser.add_argument('evidence', type=Path)
    parser.add_argument('--phase-ms', type=int, default=82500)
    args = parser.parse_args()
    raise SystemExit(0 if main(args.project, args.desktop, args.evidence, args.phase_ms) else 1)
