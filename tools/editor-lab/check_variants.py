"""Check native model and audio comparisons in the isolated GPUI lab."""
import math
from pathlib import Path
import re
import sys


def require(ok, message):
    if not ok:
        raise ValueError(message)


def check(trace):
    steps = 'open orbit zoom current proposed sound oldwave newwave return finish'.split()
    def events(prefix):
        rows = re.findall(r'^MAGS_' + prefix + r' before=(\w+) (.+)$', trace, re.M)
        require([s for s, _ in rows] == steps, f'Incomplete or duplicate {prefix} events')
        return {s: dict(field.split('=', 1) for field in line.split() if '=' in field)
                for s, line in rows}

    views = events('VARIANT')
    sizes = events('SIZE')
    pages = events('OUTPUT')
    for step in steps:
        v = views[step]
        require(v['offline'] == 'true', 'Live review in offline lab')
        if step in ('open', 'finish'):
            require(pages[step]['tab'] == 'Home' and v['kind'] == 'none', 'Scene did not return')
            continue
        mesh = step in ('orbit', 'zoom', 'current', 'proposed', 'sound')
        require(v['pair'] == 'true' and v['kind'] == ('mesh' if mesh else 'audio'),
                f'No actual media pair at {step}')
        require((v['current'] == 'true') == (step in ('proposed', 'newwave')), f'Wrong side at {step}')
        require(pages[step]['ready'] == 'true' and pages[step]['review'] == 'Some(1)',
                'Original submission lost')
    require(views['orbit']['value'] != views['zoom']['value'], 'No orbit')
    require(views['zoom']['setting'] != views['current']['setting'], 'No zoom')
    for key in ('value', 'setting'):
        require(len({views[s][key] for s in ('current', 'proposed', 'sound')}) == 1, 'View reset')
    for axis, ratio in zip('xyz', (1.45, .68, 1.45)):
        a, b, restored = (float(sizes[s][axis]) for s in ('current', 'proposed', 'sound'))
        require(a > 0 and a == restored and math.isclose(a * ratio, b, abs_tol=.0003), 'Wrong model extent')
    for s, length in [('oldwave', 3.), ('newwave', .70), ('return', 3.)]:
        require(float(views[s]['value']) == length and float(views[s]['setting']) == 0,
                'Stale playback or wrong waveform')
    require(all('can_decide=false' in row for row in trace.splitlines() if row.startswith('MAGS_COMPARISON ')),
            'Decisions exposed in the lab')


if __name__ == '__main__':
    lab = Path(sys.argv[1])
    check((lab / 'input.log').read_text())
    require((lab / 'before').read_bytes() == (lab / 'after').read_bytes(), 'Preview changed source files')
    print('GPUI orbit, zoom, GLB dimensions, both audio waveforms, unchanged source and Scene return passed')
