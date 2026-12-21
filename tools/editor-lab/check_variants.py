"""Check native model and audio comparisons in the isolated GPUI lab."""
import math
from pathlib import Path
import re
import sys


def require(ok, message):
    if not ok:
        raise ValueError(message)


def check(trace, manifest):
    require(not any(s in trace for s in ("MAGS_AUDIO_BLUR", "MAGS_VARIANT_GUARD", "MAGS_RECEIPT",
                                         "MAGS_CHECK_FAILED", "panicked at")), "Interrupted or unsafe variant visit")
    files = {}
    for line in manifest.splitlines():
        digest, name = line.split('  ', 1)
        require(name not in files and re.fullmatch(r'[0-9a-f]{64}', digest), 'Bad preview manifest')
        files[name] = digest
    owners = []
    for step in "open orbit zoom current proposed sound oldwave newwave return finish".split():
        if step in ("open", "finish"):
            owners.append(f"MAGS_VARIANT_OWNER {step} home")
            continue
        audio = step in ("oldwave", "newwave", "return")
        item = "Lantern_sound.wav" if audio else "Lantern.glb"
        kind = "audio" if audio else "mesh"
        current = files.get("Assets/_Project/Art/Models/pier/" + item)
        proposed = files.get("_Staging/pier/models/" + item)
        require(current and proposed and current != proposed, "Missing or identical source pair")
        owners.append(f"MAGS_VARIANT_OWNER {step} {kind} {current} {proposed}")
    require([x for x in trace.splitlines() if x.startswith("MAGS_VARIANT_OWNER")] == owners,
            "Missing foreground owner or wrong model and audio bytes")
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
        require(pages[step]['tab'] == 'Review' and pages[step]['ready'] == 'true' and pages[step]['review'] == 'Some(1)',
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
    check((lab / 'input.log').read_text(), (lab / 'before').read_text())
    require((lab / 'before').read_bytes() == (lab / 'after').read_bytes(), 'Preview changed source files')
    print('GPUI orbit, zoom, GLB dimensions, both audio waveforms, unchanged source and Scene return passed')
